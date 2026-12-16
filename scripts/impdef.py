#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""scripts/impdef.py LIB [MODULE...]: print MODULE<TAB>ORDINAL<TAB>NAME for each IMPDEF record of an OMF
library (COMENT class 0xA0, subtype 1); ordinal '-' when by name."""
import sys, struct
def pstr(b, i):
    n = b[i]; return b[i+1:i+1+n].decode('latin-1'), i+1+n
data = open(sys.argv[1], 'rb').read()
want = set(sys.argv[2:])
i = 0; page = 16
out = set()
while i + 3 <= len(data):
    t = data[i]; ln = struct.unpack_from('<H', data, i+1)[0]
    body = data[i+3:i+3+ln-1]
    if t == 0xF0:
        page = ln + 3
    if t == 0x88 and len(body) >= 3 and body[1] == 0xA0 and body[2] == 0x01:
        flag = body[3]; j = 4
        internal, j = pstr(body, j); module, j = pstr(body, j)
        if flag:
            ordinal = struct.unpack_from('<H', body, j)[0]; name = internal
        else:
            entry, j = pstr(body, j); ordinal = '-'; name = entry or internal
        if not want or module in want: out.add((module, ordinal if ordinal == '-' else int(ordinal), name))
    i += 3 + ln
    if t == 0x8A or t == 0x8B:  # MODEND: next module starts at a page boundary
        i = (i + page - 1) // page * page
    if t == 0xF1: break
for m, o, n in sorted(out, key=lambda x: (x[0], x[1] if x[1] != '-' else 99999, x[2])):
    print(f"{m}\t{o}\t{n}")
