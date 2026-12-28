#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# docs.sh cost          where the documents cost context: what is loaded
#                       often, lines a search shows whole, sections read whole
# docs.sh lost FILE...  names, links and ADR numbers that the last commit's
#                       FILE has and the working tree's has not
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
export LC_ALL=C
LINE=400      # bytes of a line that is long for a search
SECTION=8000  # bytes of a section that is long to read
case ${1:-} in
cost)
    echo "loaded in every session, or with a part or a skill (bytes):"
    wc -c CLAUDE.md .claude/rules/*.md .claude/skills/*/SKILL.md | sort -rn
    echo; echo "lines over $LINE bytes (how many, their bytes, the longest):"
    for f in *.md doc/*.md samples/README.md; do
        awk -v f="$f" -v max=$LINE 'length > max { n++; b += length; if (length > m) m = length } END { if (n) print n, b, m, f }' "$f"
    done | sort -k2 -rn
    echo; echo "sections over $SECTION bytes:"
    for f in *.md doc/*.md samples/README.md; do
        awk -v f="$f" -v max=$SECTION '
            function done_() { if (b > max) print b, f, h }
            /^```/ { code = !code }
            /^#/ && !code { done_(); h = $0; b = 0 }
            { b += length + 1 }
            END { done_() }' "$f"
    done | sort -rn ;;
lost)
    shift
    facts() { grep -oE '`[^`]+`|\]\([^)]+\)|ADR-[0-9]{4}' | sort -u; }
    for f in "$@"; do
        echo "$f:"
        comm -23 <(git show "HEAD:$f" | facts) <(facts < "$f") | sed 's/^/  /'
    done ;;
*) echo "usage: docs.sh cost | lost FILE..." >&2; exit 2 ;;
esac
