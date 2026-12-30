#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# ci/sample_tests.sh - the integration tests that run the given samples,
# a name a line, for the push's quick check of their GCC and clang builds
# (ci/matrix.sh sdk-samples, ADR-0106 addendum 2026-12-30):
#
#   ci/sample_tests.sh pm_focus_test pm_send_test
#
# A test counts when it names `samples/NAME/` or `"NAME"`, itself or through
# a constant or a helper function of the same file that does. The tests of
# tests/integration/own_builds.rs build their programs themselves and are
# not among them. Says on stderr which samples have no test.
set -euo pipefail
[ $# -gt 0 ] || exit 0
cd "$(dirname "$(readlink -f "$0")")/.."
export LC_ALL=C
for name in "$@"; do
    found=$(awk -v name="$name" '
        # An item is a fn, const or static at the start of a line, up to the next.
        function finish() { if (item != "") { body[++n] = text; id[n] = item; test[n] = is_test }; text = ""; item = "" }
        /^#\[test\]/ { finish(); marked = 1; next }
        /^#\[|^\/\/|^$/ { next }
        match($0, /^(pub(\([a-z]+\))? )?(fn|const|static) [A-Za-z_0-9]+/) {
            finish(); item = substr($0, RSTART, RLENGTH); sub(/.* /, "", item); is_test = marked; marked = 0
        }
        { text = text " " $0 }
        END {
            finish()
            for (i = 1; i <= n; i++)
                if (id[i] != "sample_path" && (index(body[i], "samples/" name "/") || index(body[i], "\"" name "\""))) hit[i] = 1
            do {
                more = 0
                for (i = 1; i <= n; i++) if (hit[i] && !test[i] && !done[i]) {
                    done[i] = 1
                    for (j = 1; j <= n; j++)
                        if (!hit[j] && match(body[j], "[^A-Za-z_0-9]" id[i] "[^A-Za-z_0-9]")) { hit[j] = 1; more = 1 }
                }
            } while (more)
            for (i = 1; i <= n; i++) if (hit[i] && test[i]) print id[i]
        }' tests/integration.rs)
    if [ -n "$found" ]; then echo "$found"; else echo "ci/sample_tests.sh: no integration test names $name" >&2; fi
done | sort -u
