#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# disk.sh - what this project keeps on the disk that can be made again.
#
#   disk.sh list            sizes, and what each one costs to make again
#   disk.sh remove ITEM...  remove items, named exactly as `list` prints them
#
# `remove` takes nothing that `list` does not name, so a path typed wrong is
# refused rather than removed. It refuses everything while a build, a test
# or a push works in the tree.

set -uo pipefail
ROOT=${WARPINE_ROOT:-$(git -C "$(dirname "$(readlink -f "$0")")" rev-parse --show-toplevel)} || exit 2
cd "$ROOT" || exit 2
IMAGE=localhost/warpine-ci

# The items there are: "ITEM<TAB>what it is and what it costs".
items() {
    local d
    [ -d target/debug/incremental ] && printf '%s\t%s\n' target/debug/incremental "compiler cache; the next debug build is slower"
    [ -d target/debug ] && printf '%s\t%s\n' target/debug "debug build; all of it is built again"
    [ -d target/release ] && printf '%s\t%s\n' target/release "release build; built again when needed (slow: LTO)"
    [ -d target/ci ] && printf '%s\t%s\n' target/ci "the pre-push suite's build; the next push builds it again"
    [ -d target/desktop-check ] && printf '%s\t%s\n' target/desktop-check "what ci/check_desktop.sh left"
    [ -d samples/build ] && printf '%s\t%s\n' samples/build "GCC's and clang's samples; samples/build_sdk.sh makes them"
    # Every other build folder of cargo's, by the tag cargo puts into it or
    # into its folder for a target; none within another.
    while IFS= read -r d; do
        [ -n "$(find "$d" -maxdepth 2 -name CACHEDIR.TAG -print -quit)" ] || continue
        printf '%s\t%s\n' "$d" "cargo's build folder; built again when needed"
    done < <(find crates apps samples fuzz -maxdepth 3 -path samples/build -prune -o -type d \( -name target -o -name 'rust-target-*' \) -print -prune 2>/dev/null | sort)
    # The CI images but the one ci/run.sh uses now; none if that is unknown.
    if command -v podman >/dev/null && d=$(vendor/setup_ci_image.sh --print-image 2>/dev/null) && [ -n "$d" ]; then
        podman images --format '{{.Repository}}:{{.Tag}}' "$IMAGE" 2>/dev/null | grep -v '<none>' | grep -vxF -- "$d" \
            | while IFS= read -r d; do printf '%s\t%s\n' "$d" "a CI image no longer used"; done
    fi
}

size_of() {
    case $1 in
        "$IMAGE":*) podman image inspect --format '{{.Size}}' "$1" 2>/dev/null || echo 0 ;;
        *) du -xsB1 -- "$1" 2>/dev/null | cut -f1 ;;
    esac
}

# What works in the tree now, a line each.
at_work() {
    local p name at
    for p in /proc/[0-9]*; do
        name=$(cat "$p/comm" 2>/dev/null) || continue
        case $name in cargo*|rustc*|warpine*|make|podman|git|integration*|gcc|clang*|wcc386|wlink) ;; *) continue ;; esac
        at=$(readlink "$p/cwd" 2>/dev/null) || continue
        case $at/ in "$ROOT"/*) echo "$name (pid ${p#/proc/})" ;; esac
    done
}

list() {
    local item what n
    items | while IFS=$'\t' read -r item what; do
        n=$(size_of "$item")
        printf '%s\t%s\t%s\n' "${n:-0}" "$item" "$what"
    done | sort -rn | while IFS=$'\t' read -r n item what; do
        printf '%8s  %-44s %s\n' "$(numfmt --to=iec "$n")" "$item" "$what"
    done
    echo "(target/debug has target/debug/incremental in it. An image's layers may be shared, so it may free less.)"
    echo
    echo "Free: $(df -h --output=avail,size,pcent . | tail -1 | tr -s ' ')"
    local busy
    busy=$(at_work)
    [ -z "$busy" ] || { echo "At work in the tree, so nothing can be removed now:"; printf '  %s\n' "${busy//$'\n'/$'\n'  }"; }
}

remove() {
    [ $# -gt 0 ] || { echo "usage: disk.sh remove ITEM..." >&2; exit 2; }
    local known item busy failed=0
    busy=$(at_work)
    if [ -n "$busy" ]; then
        printf 'refused: at work in the tree:\n%s\n' "$busy" >&2
        exit 1
    fi
    known=$(items | cut -f1)
    # All of them are looked at before any is removed.
    for item in "$@"; do
        grep -qxF -- "$item" <<< "$known" || { echo "refused: $item is not on the list" >&2; exit 1; }
        case $item in "$IMAGE":*) continue ;; esac
        [ "$(readlink -f -- "$item")" = "$ROOT/$item" ] || { echo "refused: $item leads elsewhere by a symbolic link" >&2; exit 1; }
        [ -z "$(git ls-files -- "$item" | head -1)" ] || { echo "refused: $item has files that git tracks" >&2; exit 1; }
        git check-ignore -q -- "$item" || { echo "refused: git does not ignore $item" >&2; exit 1; }
    done
    for item in "$@"; do
        case $item in
            "$IMAGE":*) podman rmi -- "$item" >/dev/null ;;
            *) rm -rf --one-file-system -- "${ROOT:?}/$item" ;;
        esac && echo "removed $item" || { echo "FAILED  $item" >&2; failed=1; }
    done
    echo "Free: $(df -h --output=avail,size,pcent . | tail -1 | tr -s ' ')"
    exit $failed
}

case ${1:-list} in
    list) list ;;
    remove) shift; remove "$@" ;;
    *) echo "usage: disk.sh [list | remove ITEM...]" >&2; exit 2 ;;
esac
