#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Break the long lines of Markdown documents where a sentence ends.

    tools/doc_lines.py FILE.md...        rewrite them
    tools/doc_lines.py --check FILE.md...  only name those that have any

A search shows whole lines, so a paragraph on one line of 5 KB is shown for
one word of it. Markdown joins the lines of a paragraph again: the page looks
the same. Left alone: code blocks, tables, headings and generated parts
(between `<!-- NAME:begin … -->` and `<!-- NAME:end -->`).
"""
import re
import sys

LONG = 240      # a line up to this length stays
JOINED = 160    # short sentences share a line up to this length
TOO_LONG = 400  # a sentence longer than this is broken inside too

# What would begin a block of its own at the start of a line.
BLOCK = re.compile(r"([-+*]|\d+[.)])(\s|$)|#|>|\||=|<|~~~|```|-{3}|:|\[[^\]]*\]:")
START = re.compile(r"^(\s*)((?:[-*+]|\d+[.)])\s+(?:\[[ x]\]\s+)?)?")


def masked(text):
    """TEXT with code spans, link targets and link texts blanked out."""
    blank = lambda m: "\0" * len(m.group())
    text = re.sub(r"(`+)(?!`).*?(?<!`)\1(?!`)", blank, text)
    text = re.sub(r"\]\([^)]*\)", blank, text)
    return re.sub(r"\[[^\]\0]*(?=\0)|\[[^\]]*\]|<[^>]*>|https?://\S+", blank, text)


def cut(text, pattern, longest):
    """TEXT in pieces that end where PATTERN does, joined up to LONGEST."""
    hidden, pieces, begin = masked(text), [], 0
    for m in re.finditer(pattern, hidden):
        if not BLOCK.match(text, m.end()):
            pieces.append(text[begin:m.end()].rstrip(" "))
            begin = m.end()
    pieces.append(text[begin:])
    lines = [pieces[0]]
    for piece in pieces[1:]:
        if len(lines[-1]) + 1 + len(piece) <= longest:
            lines[-1] += " " + piece
        else:
            lines.append(piece)
    return lines


def broken(text):
    out = []
    for sentence in cut(text, r"[.?!:][)\"*]* (?=\S)", JOINED):
        parts = [sentence]
        for pattern in (r"; (?=\S)", r", (?=\S)"):
            parts = [p for s in parts for p in (cut(s, pattern, LONG) if len(s) > TOO_LONG else [s])]
        out += parts
    return out


def rewrite(text):
    out, fence, generated = [], None, False
    for line in text.split("\n"):
        mark = re.match(r"\s*(?:[-*+] )?\s*(```+|~~~+)", line)
        if fence:
            fence = None if mark and mark.group(1).startswith(fence) else fence
        elif mark:
            fence = mark.group(1)
        elif re.match(r"<!-- [\w-]+:(begin|end)\b", line):
            generated = ":begin" in line
        elif not generated and len(line) > LONG and not re.match(r"\s*[|#<>]", line):
            start = START.match(line)
            rest = line[start.end():]
            if not line.endswith("  ") and not rest.startswith("|"):
                indent = start.group(1) + " " * len(re.sub(r"\[[ x]\]\s+$", "", start.group(2) or ""))
                first, *more = broken(rest)
                out.append(line[:start.end()] + first)
                out += [indent + m for m in more]
                continue
        out.append(line)
    return "\n".join(out)


def main():
    check = sys.argv[1:2] == ["--check"]
    stale = 0
    for name in sys.argv[1 + check:]:
        with open(name, encoding="utf-8") as f:
            old = f.read()
        new = rewrite(old)
        if new != old:
            stale += 1
            print(name)
            if not check:
                with open(name, "w", encoding="utf-8") as f:
                    f.write(new)
    sys.exit(1 if check and stale else 0)


if __name__ == "__main__":
    main()
