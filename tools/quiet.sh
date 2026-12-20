#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# tools/quiet.sh - run a build command and show only what went wrong.
#
#   tools/quiet.sh make -C sdk we
#
# The command's whole output goes to a log; the lines that name an error
# or a warning ("error:", "warning:", make's "Error N", cargo's
# "error[E...]") are printed, then one line: ok or FAILED, with the log's
# path. The exit code is the command's. A compiler flag such as -Werror in
# an echoed command line is not a finding.

set -uo pipefail
if [ $# -eq 0 ]; then echo "usage: tools/quiet.sh COMMAND [ARGUMENT...]" >&2; exit 2; fi
LOG=${QUIET_LOG:-$(mktemp "${TMPDIR:-/tmp}/quiet.XXXXXX.log")}
"$@" > "$LOG" 2>&1
code=$?
grep -nE '(error|warning)(\[[A-Z0-9]+\])?:|\*\*\* .*Error [0-9]+|^FAILED' "$LOG" | cut -c1-300 | head -"${QUIET_LINES:-40}"
if [ $code -eq 0 ]; then echo "ok: $* (log: $LOG)"; else echo "FAILED ($code): $* (log: $LOG)"; fi
exit $code
