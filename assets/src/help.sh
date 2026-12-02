#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Compile Warpine's help library (ADR-0143) with the pinned Open Watcom
# wipfc (./vendor/setup_watcom.sh): assets/help/wphelp.ipf -> wphelp.hlp.
# Run from the repository root.
set -eu
watcom="$PWD/vendor/watcom"
cd assets/help
WATCOM="$watcom" WIPFC="$watcom/wipfc" "$watcom/binl64/wipfc" -q wphelp.ipf -o wphelp.hlp
