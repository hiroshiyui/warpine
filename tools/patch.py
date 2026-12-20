#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""tools/patch.py - several text replacements, all of them or none.

    python3 tools/patch.py SPEC.py [--dry-run]

SPEC.py is Python that calls

    sub(path, old, new, count=1)   # `old` occurs exactly `count` times
    insert_after(path, anchor, text)
    insert_before(path, anchor, text)

Paths are relative to the repository's root. Every call works on the
file's text in memory, in order, so a later call sees an earlier one's
result. Nothing is written until the whole spec has run: when one `old`
or `anchor` is not found the number of times it should be, the script
says which and leaves every file as it was, so the spec can be corrected
and run again. --dry-run checks without writing.
"""
import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


class Mismatch(Exception):
    pass


def main():
    args = [a for a in sys.argv[1:] if a != '--dry-run']
    dry = '--dry-run' in sys.argv[1:]
    if len(args) != 1:
        print(__doc__, file=sys.stderr)
        return 2
    texts = {}      # path -> the text as the spec has changed it
    original = {}   # path -> the text as read
    calls = [0]

    def load(path):
        full = path if os.path.isabs(path) else os.path.join(ROOT, path)
        if full not in texts:
            with open(full, encoding='utf-8') as f:
                original[full] = texts[full] = f.read()
        return full

    def sub(path, old, new, count=1):
        calls[0] += 1
        full = load(path)
        found = texts[full].count(old)
        if found != count:
            first = old.strip().splitlines()[0][:90] if old.strip() else repr(old)
            raise Mismatch(f'replacement {calls[0]} ({path}): found {found} time(s), expected {count}: {first!r}')
        texts[full] = texts[full].replace(old, new)

    def insert_after(path, anchor, text):
        sub(path, anchor, anchor + text)

    def insert_before(path, anchor, text):
        sub(path, anchor, text + anchor)

    with open(args[0], encoding='utf-8') as f:
        spec = f.read()
    try:
        exec(compile(spec, args[0], 'exec'), {'sub': sub, 'insert_after': insert_after, 'insert_before': insert_before})
    except Mismatch as e:
        print(f'patch.py: {e}\npatch.py: nothing written', file=sys.stderr)
        return 1
    changed = [p for p in texts if texts[p] != original[p]]
    if not dry:
        for p in changed:
            with open(p, 'w', encoding='utf-8') as f:
                f.write(texts[p])
    print(f'patch.py: {calls[0]} replacement(s), {len(changed)} file(s) {"would change" if dry else "changed"}')
    for p in changed:
        print('  ' + os.path.relpath(p, ROOT))
    return 0


if __name__ == '__main__':
    sys.exit(main())
