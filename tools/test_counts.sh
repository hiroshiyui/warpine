#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# tools/test_counts.sh - count the tests and hold the documents to it.
#
#   tools/test_counts.sh            # print the counts
#   tools/test_counts.sh --check    # exit 1 when CLAUDE.md's line differs
#   tools/test_counts.sh --write    # rewrite CLAUDE.md's line
#
# The tests are listed, not run (`cargo test -- --list`, which builds
# them): the unit tests of each binary (with them every test target but
# tests/integration.rs, as the documents count), and the integration
# tests. The
# line of CLAUDE.md's "Build & test" block is
#   cargo test    # N unit tests (A warpine + B gen_api + ...) + M integration tests
# After --check or --write, every other line of README.md, CLAUDE.md and
# doc/*.md that still names the old totals is printed, to be corrected by
# hand: their wording differs from document to document.

set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"
mode=${1:-print}
case "$mode" in print|--check|--write) ;; *) echo "usage: tools/test_counts.sh [--check|--write]" >&2; exit 2 ;; esac

LIST=$(mktemp "${TMPDIR:-/tmp}/test_counts.XXXXXX")
trap 'rm -f "${LIST:?}"' EXIT
# TEST_COUNTS_LIST: a saved listing (cargo's output, both streams) to count
# instead of building.
if [ -n "${TEST_COUNTS_LIST:-}" ]; then cp "$TEST_COUNTS_LIST" "$LIST"; else cargo test -- --list > "$LIST" 2>&1 || { tail -20 "$LIST" >&2; exit 1; }; fi

python3 - "$LIST" "$mode" <<'PY'
import glob, re, sys
listing, mode = sys.argv[1], sys.argv[2]
units, others, current = [], [], None
for line in open(listing, errors='replace'):
    m = re.match(r'\s*Running (unittests )?(\S+)(?: \((\S+)\))?', line)
    if m:
        # The binary's name, without cargo's hash: gen_api for
        # src/bin/gen_api/main.rs, warpine for src/main.rs.
        built = m.group(3) or m.group(2)
        name = re.sub(r'-[0-9a-f]{8,}$', '', re.sub(r'\.rs$', '', built.split('/')[-1]))
        current = (bool(m.group(1)), name)
        continue
    m = re.match(r'(\d+) tests?, \d+ benchmarks?', line)
    if m and current:
        (units if current[0] else others).append((current[1], int(m.group(1))))
        current = None
# The documents count every test target but tests/integration.rs among
# the unit tests (tests/guest_text.rs too), in the order CLAUDE.md's line
# has them; a new target comes last.
integration = sum(c for n, c in others if n == 'integration')
units = [(n, c) for n, c in units + [o for o in others if o[0] != 'integration'] if c]
line = re.search(r'# \d+ unit tests \(([^)]*)\)', open('CLAUDE.md').read())
order = re.findall(r'\d+ (\w+)', line.group(1)) if line else []
units.sort(key=lambda u: order.index(u[0]) if u[0] in order else len(order))
unit_total = sum(c for _, c in units)
for n, c in units:
    print(f'{c:6}  {n}')
print(f'{unit_total:6}  unit tests in all')
print(f'{integration:6}  integration tests')
parts = ' + '.join(f'{c} {n}' for n, c in units)
want = f'# {unit_total} unit tests ({parts}) + {integration} integration tests'
print('\nCLAUDE.md: ' + want)
if mode == 'print':
    sys.exit(0)
text = open('CLAUDE.md').read()
m = re.search(r'# (\d+) unit tests \([^)]*\) \+ (\d+) integration tests', text)
if not m:
    print('test_counts.sh: CLAUDE.md has no such line', file=sys.stderr)
    sys.exit(1)
old_unit, old_integration = m.group(1), m.group(2)
same = m.group(0) == want
if same:
    print('CLAUDE.md is current')
elif mode == '--write':
    open('CLAUDE.md', 'w').write(text.replace(m.group(0), want))
    print(f'CLAUDE.md rewritten (was {old_unit} unit, {old_integration} integration)')
else:
    print('CLAUDE.md differs: ' + m.group(0))
# Other lines that still name the old totals.
stale = [n for n, new in ((old_unit, str(unit_total)), (old_integration, str(integration))) if n != new]
if stale:
    pattern = re.compile(r'(?<![\d.])(' + '|'.join(stale) + r')(?![\d.])')
    for path in ['README.md', 'CLAUDE.md'] + sorted(glob.glob('doc/*.md')):
        for i, line in enumerate(open(path, errors='replace'), 1):
            if pattern.search(line) and re.search(r'test', line, re.I):
                print(f'  still the old count: {path}:{i}: {line.strip()[:140]}')
sys.exit(0 if same or mode == '--write' else 1)
PY
