#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# tools/layout.sh - a structure's layout as the C SDK declares it, for a
# 32-bit program and for a WE (64-bit) program, side by side.
#
#   tools/layout.sh BOOKPAGEINFO [MENUITEM ...]
#
# For each type: every field's offset at both widths and the size and
# alignment, from clang's own record layout (-fdump-record-layouts), so
# the packing of the headers (PM's are packed to 2) is taken into account.
# A field whose offset differs is marked with "<". Needs clang.
# LAYOUT_INCLUDES adds headers beside <os2.h> (space-separated, e.g.
# "rexxsaa.h os2me.h").

set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
if [ $# -eq 0 ]; then echo "usage: tools/layout.sh TYPE [TYPE...]" >&2; exit 2; fi
command -v clang > /dev/null || { echo "layout.sh: clang is needed" >&2; exit 2; }
WORK=$(mktemp -d "${TMPDIR:-/tmp}/layout.XXXXXX")
trap 'rm -rf "${WORK:?}"' EXIT

{
    echo '#include <os2.h>'
    for h in ${LAYOUT_INCLUDES:-}; do echo "#include <$h>"; done
    i=0
    for t in "$@"; do echo "static const unsigned long layout_size_$i = sizeof($t);"; i=$((i + 1)); done
} > "$WORK/layout.c"

# dump WIDTH: clang's record layouts for the types, one file per width.
dump() {
    local flags=(-ffreestanding -nostdinc -isystem "$ROOT/sdk/include" -isystem "$(clang -print-file-name=include)"
                 -fsyntax-only -Wno-unused-const-variable -Xclang -fdump-record-layouts)
    if [ "$1" = 64 ]; then flags=(-m64 "${flags[@]}"); else flags=(-m32 "${flags[@]}"); fi
    clang "${flags[@]}" "$WORK/layout.c" > "$WORK/dump$1" 2> "$WORK/err$1" || { cat "$WORK/err$1" >&2; exit 1; }
}
dump 32
dump 64

# The fields of the record a typedef names: "offset name" lines, nested
# members by their dotted path, then "sizeof N align N".
python3 - "$WORK" "$@" <<'PY'
import re, sys
work, types = sys.argv[1], sys.argv[2:]

def records(path):
    """clang's dump: {record name: (fields [(offset, depth, text)], sizeof, align)}."""
    out, cur, name = {}, None, None
    for line in open(path):
        if line.startswith('*** Dumping AST Record Layout'):
            cur, name = [], None
            continue
        if cur is None:
            continue
        m = re.match(r'\s*(\d+)(?::[\d-]+)? \|( *)(.*)', line)
        if m:
            off, depth, text = int(m.group(1)), len(m.group(2)) // 2, m.group(3).rstrip()
            if name is None:
                name = re.sub(r'^(struct|union) ', '', text)
            else:
                cur.append((off, depth, text))
            continue
        m = re.match(r'\s*\| \[sizeof=(\d+), align=(\d+)', line)
        if m and name is not None:
            out[name] = (cur, int(m.group(1)), int(m.group(2)))
            cur = None
    return out

r32, r64 = records(f'{work}/dump32'), records(f'{work}/dump64')

def find(recs, ty):
    # The typedef's own name, or the usual tag spellings.
    for cand in (ty, '_' + ty, ty.lstrip('_'), ty.lower(), '_' + ty.lower()):
        if cand in recs:
            return recs[cand]
    return None

status = 0
for ty in types:
    a, b = find(r32, ty), find(r64, ty)
    if a is None or b is None:
        print(f'{ty}: no record of that name (a typedef of another tag? known: '
              + ', '.join(sorted(n for n in r32 if ty.strip('_').lower() in n.lower())[:8]) + ')')
        status = 1
        continue
    print(f'{ty}: {a[1]} bytes (align {a[2]}) in a 32-bit program, {b[1]} bytes (align {b[2]}) in a WE program')
    print(f'  {"32-bit":>6} {"WE":>6}  field')
    rows = max(len(a[0]), len(b[0]))
    for i in range(rows):
        fa = a[0][i] if i < len(a[0]) else None
        fb = b[0][i] if i < len(b[0]) else None
        text = (fa or fb)[2]
        depth = (fa or fb)[1]
        oa = str(fa[0]) if fa else '-'
        ob = str(fb[0]) if fb else '-'
        mark = ' <' if oa != ob else ''
        print(f'  {oa:>6} {ob:>6}  {"  " * (depth - 1)}{text}{mark}')
sys.exit(status)
PY
