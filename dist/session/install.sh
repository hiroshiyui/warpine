#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Install the Warpine login session (ADR-0206): warpine-session into
# PREFIX/bin and warpine.desktop into PREFIX/share/wayland-sessions, where
# display managers look (PREFIX defaults to /usr/local; that needs root).
#   dist/session/install.sh [PREFIX]
#   dist/session/install.sh --remove [PREFIX]
set -eu
remove=false
if [ "${1:-}" = "--remove" ]; then remove=true; shift; fi
prefix=${1:-/usr/local}
here=$(dirname "$0")
if $remove; then
    rm -f "$prefix/bin/warpine-session" "$prefix/share/wayland-sessions/warpine.desktop"
    echo "removed the Warpine session from $prefix"
    exit 0
fi
install -d "$prefix/bin" "$prefix/share/wayland-sessions"
install -m 0755 "$here/warpine-session" "$prefix/bin/warpine-session"
install -m 0644 "$here/warpine.desktop" "$prefix/share/wayland-sessions/warpine.desktop"
echo "installed: $prefix/bin/warpine-session, $prefix/share/wayland-sessions/warpine.desktop"
