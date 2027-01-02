#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# ci/check_desktop.sh - check Warpine's confinement on a real desktop.
#
#   ci/check_desktop.sh            # from the repository, in a desktop session
#   ci/check_desktop.sh wps-shell  # only the checks named
#
# CI tests the Landlock sandbox (ADR-0111) and the seccomp deny lists
# (ADR-0124) only with SDL's dummy drivers. This runs a few samples on the
# session's real display and sound (Wayland or X11, PipeWire or
# PulseAudio, the GPU's drivers) twice: confined, and with
# WARPINE_SANDBOX=off (which lifts both). Both layers refuse rather than
# kill (Landlock EACCES, seccomp EPERM), so a path they block shows up as a
# quieter run: a missing driver, a warning, a check that fails. Each check
# compares the two runs; with strace installed it also lists the calls only
# the confined run had refused.
#
# Windows open and sounds play for a few seconds each; every sample ends
# itself through a GUI script.
#
# CHECK_SHOTS=1 also takes a screenshot of each windowed check's window,
# open and confined, with the desktop's own tool (KDE's spectacle, of the
# active window: keep your hands off while it runs), and flags a confined
# window with almost no colours where the open one has many. A program's
# own view cannot see such a blank window: on 2026-12-11 NVIDIA's driver
# without its device files reported every frame drawn and presented while
# the window stayed white. Screenshots stay in target/desktop-check. The logs and target/desktop-check/summary.txt
# stay for a report. Needs KVM and the Open Watcom samples (make -C samples).
set -uo pipefail
ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
cd "$ROOT"
OUT="$ROOT/target/desktop-check"
mkdir -p "$OUT"
SUMMARY="$OUT/summary.txt"

if [ "${SDL_VIDEODRIVER:-}" = dummy ] || [ "${SDL_AUDIODRIVER:-}" = dummy ]; then
    echo "check_desktop.sh: SDL_VIDEODRIVER / SDL_AUDIODRIVER is dummy: this checks no real desktop" >&2
fi
[ -e /dev/kvm ] || { echo "check_desktop.sh: /dev/kvm is missing" >&2; exit 1; }
cargo build -q || exit 1
WARPINE="$ROOT/target/debug/warpine"
STRACE=$(command -v strace || true)
# Screenshots (CHECK_SHOTS=1): when, in seconds after the start, each
# windowed check's window is taken (its content drawn, before it quits).
SHOT_TOOL=""
[ -n "${CHECK_SHOTS:-}" ] && SHOT_TOOL=$(command -v spectacle || true)
declare -A SHOT_AT=([pm-window]=3.5 [pkg-local]=3.5 [vio-window]=2 [wps-taskbar]=5.5 [vulkan]=5 [pkg-vulkan]=5)
if [ -n "${CHECK_SHOTS:-}" ] && [ -z "$SHOT_TOOL" ]; then
    echo "check_desktop.sh: CHECK_SHOTS needs spectacle (KDE); no screenshots taken" >&2
fi

# name | sample | GUI script | marker of a complete run. A VIO program
# runs on its streams when standard output is a pipe or a file: the vio-*
# runs get a terminal through util-linux's script(1), so they open their
# window. Their output goes to the window, so their markers are the
# window and the sound device opening; every check also wants the same
# exit code confined as open. wps-shell (ADR-0162) is a session of three
# processes built by GCC, run by run_wps below: WPSHELL.EXE serving
# \PIPE\WARPINE\WPS, wps_shell_test's object calls carried out by it (a
# Settings view opening on the display), and WPSHELL /Q stopping it.
WPS="$OUT/wps"
# pkg-* (ADR-0169 step 4): samples as packages, confined in namespaces of
# their own (the default; the open run without them), on drive C of their own: pkg-audio
# with the `sound` grant (PipeWire's and PulseAudio's sockets mounted in),
# pkg-local on a display of its own (WARPINE_DESKTOP=local: Wayland's or
# X11's socket mounted in).
#
# host-notify (ADR-0171 step 3 and addendum): host_notify_test, built by
# GCC, shows three notifications on the session's desktop through the
# desktop server (WARPINE_NOTIFICATIONS=host, so a failure is a FAIL line,
# not a window on Warpine's desktop): a plain one, one with an icon (a
# terminal) and one with the actions Open and Later. Each run then waits
# up to 30 s: choose an action (or close the notification) and the summary
# shows what came back to the program ("event: ..."). Look at the icon and
# the buttons too: the script cannot see them.
#
# wps-taskbar (ADR-0192): WPSHELL /DESKTOP on the display, its Task Bar
# across the top and the LaunchPad, with pm_font_test started on its own.
# The desktop server's script maximizes the program (Alt+F10), dumps the
# desktop, presses Ctrl+Esc (the bar's Window List, from another program)
# and dumps it again, then shuts the session down from the bar's Warpine
# menu. The dumps must show the bar on top, the maximized frame below it
# and the Window List over the bar.
#
# vulkan, pkg-vulkan (ADR-0217): we_vulkan_window, built by GCC, draws into
# its window with the host's own Vulkan driver, in the graphics process
# (confined by its own policy); pkg-vulkan as a package with the `gpu`
# grant. The window turns from red to green, then orange. A "skip" line in
# their logs means the driver was not found.
PKG="$OUT/pkg"
CHECKS=(
    "pm-window|samples/pm_bench/pm_bench.exe|5000 quit|pm_bench: done"
    "pm-audio|samples/pm_audio_test/pm_audio_test.exe|15000 quit|pm_audio_test: done"
    "vio-window|samples/hello/hello.exe|3000 quit|SDL video driver"
    "vio-audio|samples/audio_test/audio_test.exe|10000 quit|SDL audio driver"
    "wps-shell|$WPS/wps_shell_test.exe||wps_shell_test: done 16/16"
    "host-notify|$WPS/host_notify_test.exe|45000 quit|host_notify_test: done 8/8"
    "wps-taskbar|$WPS/wpshell.exe||wpshell: stopped"
    "pkg-audio|$PKG/AUDIO.WAP|15000 quit|pm_audio_test: done"
    "pkg-local|$PKG/LOCAL.WAP|5000 quit|pm_bench: done"
    "vulkan|$WPS/we_vulkan_window.exe|7000 key alt+f4|we_vulkan_window: closed, and Vulkan with it"
    "pkg-vulkan|$PKG/VULKAN.WAP|7000 key alt+f4|we_vulkan_window: closed, and Vulkan with it"
)

# The pkg-* packages, packed by wap.
build_pkg() {
    cargo build -q --bin wap || return
    rm -rf "$PKG"
    mkdir -p "$PKG/audio" "$PKG/local"
    cp samples/pm_audio_test/pm_audio_test.exe "$PKG/audio/AUDIO.EXE" || return
    printf '[package]\nid = "org.warpine.check.audio"\nname = "Audio"\nversion = "1"\nprogram = "AUDIO.EXE"\n[permissions]\ndevices = ["sound"]\n' \
        > "$PKG/audio/WAP.TOML"
    cp samples/pm_bench/pm_bench.exe "$PKG/local/LOCAL.EXE" || return
    printf '[package]\nid = "org.warpine.check.local"\nname = "Local"\nversion = "1"\nprogram = "LOCAL.EXE"\n' > "$PKG/local/WAP.TOML"
    "$ROOT/target/debug/wap" build "$PKG/audio" -o "$PKG/AUDIO.WAP" > /dev/null \
        && "$ROOT/target/debug/wap" build "$PKG/local" -o "$PKG/LOCAL.WAP" > /dev/null \
        || echo "check_desktop.sh: packing the pkg-* samples failed" >&2
}
build_pkg

# The wps-shell programs, built by GCC (as the integration test builds them).
build_wps() {
    command -v gcc >/dev/null || { echo "check_desktop.sh: no gcc, wps-shell skipped" >&2; return; }
    cargo build -q --bin lx_link --bin somidl --bin os2rc || return
    local d
    for d in samples/wps_dll_test apps/wpshell samples/wps_shell_test samples/host_notify_test; do
        make -s -C "$d" CC=gcc BUILD="$WPS" OS2_BUILD="$WPS/sdk" \
            LX_LINK="$ROOT/target/debug/lx_link" SOMIDL="$ROOT/target/debug/somidl" \
            OS2_RC="$ROOT/target/debug/os2rc" > "$OUT/wps-build.log" 2>&1 \
            || { echo "check_desktop.sh: building $d failed (see $OUT/wps-build.log)" >&2; rm -f "$WPS/wps_shell_test.exe" "$WPS/host_notify_test.exe"; return; }
    done
}
rm -rf "$WPS"
build_wps

# we_vulkan_window, alone and packed.
build_vulkan() {
    command -v gcc >/dev/null || return
    vendor/setup_vulkan_headers.sh > "$OUT/vulkan-build.log" 2>&1 \
        && make -s -C samples/we_vulkan_window CC=gcc BUILD="$WPS" OS2_BUILD="$WPS/sdk" \
            LX_LINK="$ROOT/target/debug/lx_link" >> "$OUT/vulkan-build.log" 2>&1 \
        || { echo "check_desktop.sh: building we_vulkan_window failed (see $OUT/vulkan-build.log)" >&2; rm -f "$WPS/we_vulkan_window.exe"; return; }
    mkdir -p "$PKG/vulkan"
    cp "$WPS/we_vulkan_window.exe" "$PKG/vulkan/VULKAN.EXE"
    printf '[package]\nformat = "6"\nid = "org.warpine.check.vulkan"\nname = "Vulkan"\nversion = "1"\nprogram = "VULKAN.EXE"\n[permissions]\ndevices = ["gpu"]\n' \
        > "$PKG/vulkan/WAP.TOML"
    "$ROOT/target/debug/wap" build "$PKG/vulkan" -o "$PKG/VULKAN.WAP" > /dev/null
}
build_vulkan
command -v script >/dev/null || { echo "check_desktop.sh: script(1) (util-linux) is needed for the VIO checks" >&2; exit 1; }

# The wps-shell session: drive C and the pipes in a directory of their own
# (the user's profile untouched), the display and sound the session's.
# Its log is the program's output, then the shell's; its exit code the
# program's and the shell's; its strace log every process's.
run_wps() {
    local name=$1 mode=$2
    local log="$OUT/$name.$mode.log" home="$OUT/$name.$mode.home" i
    rm -rf "$home" "$OUT/$name.$mode".*strace*
    mkdir -m 700 -p "$home/pipes"
    rm -f "$OUT/$name.$mode.server.log"
    local -a env=(RUST_LOG=info NO_COLOR=1 XDG_DATA_HOME="$home" XDG_STATE_HOME="$home"
                  WARPINE_PIPE_DIR="$home/pipes" WARPINE_DESKTOP_LOG="$OUT/$name.$mode.server.log")
    [ "$mode" = open ] && env+=(WARPINE_SANDBOX=off)
    wps() {  # wps <strace tag> <program, in $WPS or a full path> [argument]
        local program=$2
        [ "${program#/}" = "$program" ] && program="$WPS/$program"
        local -a cmd=("$WARPINE" "$program" "${@:3}")
        [ -n "$STRACE" ] && cmd=("$STRACE" -f -qq -Z -e trace=%file,%network,%desc,%ipc -o "$OUT/$name.$mode.$1.strace" "${cmd[@]}")
        env "${env[@]}" timeout -k 10 90 "${cmd[@]}" < /dev/null
    }
    # A Memo recorded before any shell runs, which the shell makes at its start.
    wps early wps_shell_test.exe early > "$log" 2>&1
    # An installed application (`make -C apps install`'s layout), which the
    # shell gives a program object in Productivity at its start (ADR-0150
    # addendum), as the integration test installs one.
    mkdir -p "$home/warpine/drive_c/WARPINE/APPS/TEXTEDIT"
    cp "$WPS/wps_shell_test.exe" "$home/warpine/drive_c/WARPINE/APPS/TEXTEDIT/TEXTEDIT.EXE"
    # A package in APPS (ADR-0165 step 5), which the shell gives a program
    # object by its manifest's ID, as the integration test packs one.
    mkdir -p "$home/shellpkg"
    cp "$WPS/wps_shell_test.exe" "$home/shellpkg/TEST.EXE"
    printf '[package]\nid = "org.warpine.tests.shell"\nname = "Shell Test"\nversion = "1"\nprogram = "TEST.EXE"\nicon = "utilities-terminal"\n[permissions]\nread = ["C:\\\\DOCS"]\n[file-types]\nextensions = ["SHTEST"]\ntypes = ["Shell Test Data"]\n' \
        > "$home/shellpkg/WAP.TOML"
    "$ROOT/target/debug/wap" build "$home/shellpkg" -o "$home/warpine/drive_c/WARPINE/APPS/Shell.wap" > /dev/null \
        || echo "check_desktop.sh: packing the wps-shell package failed" >&2
    # The shell installed in C:\WARPINE\SHELL: only the program there may
    # serve its pipe (ADR-0162 addendum).
    local shell_dir="$home/warpine/drive_c/WARPINE/SHELL"
    mkdir -p "$shell_dir"
    cp "$WPS/wpshell.exe" "$shell_dir/WPSHELL.EXE"
    cp "$WPS/wpscls.dll" "$shell_dir/WPSCLS.DLL"
    [ -f "$WPS/wpsmemo.dll" ] && cp "$WPS/wpsmemo.dll" "$shell_dir/WPSMEMO.DLL"
    wps shell "$shell_dir/WPSHELL.EXE" > "$OUT/$name.$mode.shell.log" 2>&1 &
    local shell=$!
    for i in $(seq 300); do
        grep -q 'wpshell: serving' "$OUT/$name.$mode.shell.log" && break
        kill -0 "$shell" 2>/dev/null || break
        sleep 0.1
    done
    wps program wps_shell_test.exe >> "$log" 2>&1
    local rc=$?
    sleep 3   # the Settings view the shell opened, on the display
    wps stop "$shell_dir/WPSHELL.EXE" /Q >> "$log" 2>&1
    wait "$shell"
    local shell_rc=$?
    cat "$OUT/$name.$mode.shell.log" >> "$log"
    echo "$rc/$shell_rc" > "$OUT/$name.$mode.rc"
    [ -n "$STRACE" ] && cat "$OUT/$name.$mode".*.strace > "$OUT/$name.$mode.strace" 2>/dev/null
}

# The wps-taskbar session: the shell installed as for wps-shell, as the
# session's desktop with its Task Bar, and a program started on its own.
# The script's dumps go to the crash-dump directory, which the desktop
# server may write (XDG_STATE_HOME/warpine).
run_taskbar() {
    local name=$1 mode=$2
    local log="$OUT/$name.$mode.log" home="$OUT/$name.$mode.home" i
    local dumps="$home/state/warpine" script="$OUT/$name.$mode.script"
    rm -rf "$home" "$OUT/$name.$mode".*strace*
    rm -f "$OUT/$name.$mode".*.ppm
    mkdir -m 700 -p "$home/pipes" "$dumps" "$home/warpine/drive_c/Desktop"
    rm -f "$OUT/$name.$mode.server.log"
    local shell_dir="$home/warpine/drive_c/WARPINE/SHELL"
    mkdir -p "$shell_dir"
    cp "$WPS/wpshell.exe" "$shell_dir/WPSHELL.EXE"
    cp "$WPS/wpscls.dll" "$shell_dir/WPSCLS.DLL"
    # Times from the desktop server's start. The Warpine menu's button is
    # at the bar's left end; its last item, Shut down, by its mnemonic,
    # then Yes (the default) in the box asking.
    # The menu and the box asking are dumped too (menu.ppm, ask.ppm), to
    # see where a shut-down that did not happen stopped.
    printf '%s\n' "4000 key alt+f10" "5000 dump $dumps/max.ppm" "5500 key ctrl+esc" "6300 dump $dumps/list.ppm" \
        "6500 key esc" "7000 click 50 14" "8000 dump $dumps/menu.ppm" "8300 text d" "9500 dump $dumps/ask.ppm" \
        "9800 key enter" > "$script"
    local -a env=(RUST_LOG=info NO_COLOR=1 XDG_DATA_HOME="$home" XDG_STATE_HOME="$home/state"
                  WARPINE_PIPE_DIR="$home/pipes" WARPINE_DESKTOP_LOG="$OUT/$name.$mode.server.log")
    [ "$mode" = open ] && env+=(WARPINE_SANDBOX=off)
    tb() {  # tb <strace tag> <program> [argument...]
        local -a cmd=("$WARPINE" "${@:2}")
        [ -n "$STRACE" ] && cmd=("$STRACE" -f -qq -Z -e trace=%file,%network,%desc,%ipc -o "$OUT/$name.$mode.$1.strace" "${cmd[@]}")
        env "${env[@]}" timeout -k 10 90 "${cmd[@]}" < /dev/null
    }
    local shot="$OUT/$name.$mode.png" shot_pid=""
    rm -f "$shot"
    if [ -n "$SHOT_TOOL" ]; then
        ( sleep "${SHOT_AT[$name]}"; "$SHOT_TOOL" -b -n -a -o "$shot" > /dev/null 2>&1 ) &
        shot_pid=$!
    fi
    WARPINE_GUI_SCRIPT="$script" tb shell "$shell_dir/WPSHELL.EXE" /DESKTOP /NOLAUNCHPAD > "$OUT/$name.$mode.shell.log" 2>&1 &
    local shell=$!
    for i in $(seq 300); do
        grep -q 'wpshell: serving' "$OUT/$name.$mode.shell.log" && break
        kill -0 "$shell" 2>/dev/null || break
        sleep 0.1
    done
    tb program samples/pm_font_test/pm_font_test.exe > "$log" 2>&1
    local rc=$?
    wait "$shell"
    local shell_rc=$?
    cat "$OUT/$name.$mode.shell.log" >> "$log"
    echo "$rc/$shell_rc" > "$OUT/$name.$mode.rc"
    for i in max list menu ask; do cp "$dumps/$i.ppm" "$OUT/$name.$mode.$i.ppm" 2>/dev/null; done
    [ -n "$shot_pid" ] && wait "$shot_pid"
    [ -n "$STRACE" ] && cat "$OUT/$name.$mode".*.strace > "$OUT/$name.$mode.strace" 2>/dev/null
}

# What wps-taskbar's dumps show, as reasons it failed (none: it passed).
taskbar_dumps() {
    local mode=$1 max="$OUT/$name.$1.max.ppm" list="$OUT/$name.$1.list.ppm"
    [ -f "$max" ] && [ -f "$list" ] || { echo "$mode: no dumps"; return; }
    local w face top
    w=$(magick identify -format %w "$max")
    face=$(magick "$max" -format "%[pixel:p{$((w / 2 + 200)),14}]" info:)
    # The bar's face is a grey; the maximized frame starts just below it.
    [[ $face =~ ^(srgb|rgb)\(([0-9]+),([0-9]+),([0-9]+)\)$ ]] && [ "${BASH_REMATCH[2]}" = "${BASH_REMATCH[3]}" ] \
        && [ "${BASH_REMATCH[3]}" = "${BASH_REMATCH[4]}" ] || echo "$mode: no Task Bar across the top ($face)"
    top=$(magick "$max" -format "%[pixel:p{$((w / 2)),40}]" info:)
    [ "$top" != "$face" ] || echo "$mode: no maximized frame below the bar"
    # The Window List over the bar, by its Window List button.
    local changed
    magick "$max" -crop 180x28+100+0 +repage "$OUT/$name.$mode.a.png"
    magick "$list" -crop 180x28+100+0 +repage "$OUT/$name.$mode.b.png"
    changed=$(magick compare -metric AE "$OUT/$name.$mode.a.png" "$OUT/$name.$mode.b.png" null: 2>&1 | cut -d' ' -f1)
    rm -f "$OUT/$name.$mode.a.png" "$OUT/$name.$mode.b.png"
    [ "${changed%.*}" -gt 300 ] 2>/dev/null || echo "$mode: no Window List after Ctrl+Esc ($changed pels changed)"
}

# One run of a check: its log, and (with strace) its refused calls.
run() {
    local name=$1 sample=$2 steps=$3 mode=$4
    [ "$name" = wps-shell ] && { run_wps "$name" "$mode"; return; }
    [ "$name" = wps-taskbar ] && { run_taskbar "$name" "$mode"; return; }
    local log="$OUT/$name.$mode.log" script="$OUT/$name.script"
    printf '%s\n' "$steps" > "$script"
    # The desktop server (its own process, its own seccomp role) logs to
    # a file of its own.
    rm -f "$OUT/$name.$mode.server.log"
    local -a env=(RUST_LOG=info NO_COLOR=1 WARPINE_GUI_SCRIPT="$script" WARPINE_DESKTOP_LOG="$OUT/$name.$mode.server.log")
    [ "$mode" = open ] && env+=(WARPINE_SANDBOX=off)
    if [[ $name == pkg-* ]]; then
        local home="$OUT/$name.$mode.home"
        rm -rf "$home"
        mkdir -m 700 -p "$home"
        env+=(XDG_DATA_HOME="$home" XDG_STATE_HOME="$home/state")
        [ "$mode" = open ] && env+=(WARPINE_NAMESPACES=off) || env+=(WARPINE_NAMESPACES=on)
        [ "$name" = pkg-local ] && env+=(WARPINE_DESKTOP=local)
    fi
    # The window's screenshot, taken while the run goes on.
    local shot="$OUT/$name.$mode.png" shot_pid=""
    rm -f "$shot"
    if [ -n "$SHOT_TOOL" ] && [ -n "${SHOT_AT[$name]:-}" ]; then
        ( sleep "${SHOT_AT[$name]}"; "$SHOT_TOOL" -b -n -a -o "$shot" > /dev/null 2>&1 ) &
        shot_pid=$!
    fi
    local -a cmd=("$WARPINE" "$sample")
    [ "$name" = host-notify ] && { cmd+=(one); env+=(WARPINE_NOTIFICATIONS=host); }
    [ -n "$STRACE" ] && cmd=("$STRACE" -f -qq -Z -e trace=%file,%network,%desc,%ipc -o "$OUT/$name.$mode.strace" "${cmd[@]}")
    if [[ $name == vio-* ]]; then
        # Under a pseudo-terminal; its output is the log.
        env "${env[@]}" timeout -k 10 90 script -q -e -E never -c "$(printf '%q ' "${cmd[@]}")" "$log" \
            < /dev/null > /dev/null 2>&1
    else
        env "${env[@]}" timeout -k 10 90 "${cmd[@]}" < /dev/null > "$log" 2>&1
    fi
    echo $? > "$OUT/$name.$mode.rc"
    [ -n "$shot_pid" ] && wait "$shot_pid"
}

# Refusals known and kept (ADR-0111 addendum): the GPU drivers' shader
# disk caches in the home directory (Warpine also turns them off, so these
# should not come up), and a library naming another thread through /proc.
# In a package's namespaces (ADR-0169), NVIDIA's driver finds its device
# files owned by a root the user namespace does not map, and tries to
# fix their modes (chmod) and load its module (nvidia-modprobe), which it
# needs not: the devices are there (granted with a display of its own,
# `sandbox::nvidia_display_devices`) and drawing goes on. A run passing
# here can still draw nothing: look at pkg-local's window.
# A program reaches no D-Bus (ADR-0111 addendum 2027-01-02): PipeWire's
# library asks it for real-time threads and goes on without. The desktop
# server asks whether a new program is a package's in a way that Landlock
# refuses for any program, and then goes by what the program sends it.
EXPECTED='^(openat (/proc/self/task/[0-9]+/comm|[^ ]*/\.cache/(nvidia|mesa_shader_cache[^/ ]*|radv_builtin_shaders[^/ ]*)/[^ ]*)|chmod /dev/nvidia[a-z0-9-]*|execve [^ ]*/nvidia-modprobe|connect /run/(user/[0-9]+/bus|dbus/system_bus_socket)|openat /proc/[0-9]+/ns/mnt) '
# The graphics process's (ADR-0217), in its own checks only: the driver
# looks for a display, which it never gets (it can make no socket), for layers in the home
# directory, a way to share memory with one, and its application's file.
EXPECTED_GPU='^(socket |connect /tmp/\.X11-unix/X[0-9]+|openat (/dev/udmabuf|[^ ]*/\.local/share/vulkan/[^ ]*|[^ ]*/target/debug/warpine)) '

# The number of colours in a picture (0 when it cannot be read).
colours() { magick "$1" -format %k info: 2>/dev/null || echo 0; }

# Whether a window of $2 colours is blank beside the same window of $1:
# at most a few colours, or a twentieth of the other's.
blank_window() {
    local open=$1 confined=$2
    [ "$open" -gt 8 ] && { [ "$confined" -le 4 ] || [ $((confined * 20)) -lt "$open" ]; }
}

# A run's log and its desktop server's.
# (The server log may be missing: cat failing would fail a pipeline under
# pipefail.)
logs() { cat "$OUT/$1.$2.log" "$OUT/$1.$2.server.log" 2>/dev/null || true; }

# The refused calls of a strace log, one per line: call, first path, error.
refusals() {
    [ -f "$1" ] || return 0
    grep -E ' = -1 (EACCES|EPERM) ' "$1" \
        | sed -E 's/^[0-9]+ +//; s/^([a-z0-9_]+)\(([^"]*"([^"]*)")?.* = -1 ([A-Z]+).*/\1 \3 \4/' \
        | sort -u
}

{
    echo "Warpine desktop check, $(date -u +%Y-%m-%dT%H:%MZ), $(git rev-parse --short HEAD)"
    echo "session: ${XDG_SESSION_TYPE:-?}, WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-}, DISPLAY=${DISPLAY:-}"
    echo "sound server: $(LC_ALL=C pactl info 2>/dev/null | sed -n 's/^Server Name: //p' || true)"
    echo "kernel: $(uname -r); strace: ${STRACE:-none}"
    echo
} > "$SUMMARY"

failed=0
for check in "${CHECKS[@]}"; do
    IFS='|' read -r name sample steps marker <<< "$check"
    if [ $# -gt 0 ] && [[ " $* " != *" $name "* ]]; then continue; fi
    if [ ! -f "$sample" ]; then
        if [ "$name" = wps-shell ] || [ "$name" = host-notify ] || [ "$name" = wps-taskbar ]; then
            echo "$name: SKIPPED (not built: needs gcc; see $OUT/wps-build.log)" | tee -a "$SUMMARY"
        else
            echo "$name: SKIPPED ($sample not built: make -C samples)" | tee -a "$SUMMARY"
        fi
        continue
    fi
    echo "== $name ($sample)"
    run "$name" "$sample" "$steps" open
    run "$name" "$sample" "$steps" confined
    verdict=PASS
    reasons=()
    flag() { verdict=DIFFERENT; reasons+=("$1"); }
    for mode in open confined; do
        log="$OUT/$name.$mode.log"
        got=$(logs "$name" "$mode" | grep -c -- "$marker")
        drivers=$(logs "$name" "$mode" | grep -oE '(video|audio) driver [a-z0-9_]+' | sort -u | paste -sd, -)
        warns=$(logs "$name" "$mode" | grep -cE '\b(WARN|ERROR)\b')
        fails=$(grep -cE '\bFAIL' "$log")
        echo "  $mode: exit $(cat "$OUT/$name.$mode.rc"), marker ${got}x, $fails FAIL lines, drivers [$drivers], $warns warnings/errors" | tee -a "$SUMMARY.tmp"
        # What the person at the desktop did with the notification's actions.
        if [ "$name" = host-notify ]; then
            { grep -E 'host_notify_test: event:' "$log" || echo "host_notify_test: event: (none printed)"; } \
                | sed "s/^host_notify_test: /    $mode: /" | tee -a "$SUMMARY.tmp"
        fi
    done
    o_drv=$(logs "$name" open | grep -oE '(video|audio) driver [a-z0-9_]+' | sort -u)
    c_drv=$(logs "$name" confined | grep -oE '(video|audio) driver [a-z0-9_]+' | sort -u)
    [ "$o_drv" = "$c_drv" ] || flag "other SDL drivers"
    # Not grep -q: with pipefail, cat's SIGPIPE would count as a miss.
    logs "$name" confined | grep -- "$marker" > /dev/null || flag "no '$marker'"
    [ "$(cat "$OUT/$name.open.rc")" = "$(cat "$OUT/$name.confined.rc")" ] || flag "another exit code"
    grep -E '\bFAIL' "$OUT/$name.confined.log" > /dev/null && flag "FAIL lines"
    if [ "$name" = wps-shell ]; then
        for want in "open -> 1" "wpshell: stopped"; do
            grep -F -- "$want" "$OUT/$name.confined.log" > /dev/null || flag "no '$want' from the shell"
        done
    fi
    if [ "$name" = wps-taskbar ]; then
        grep -F "the desktop open" "$OUT/$name.confined.log" > /dev/null || flag "no desktop from the shell"
        grep -F "no Task Bar" "$OUT/$name.confined.log" > /dev/null && flag "no Task Bar from the shell"
        for mode in open confined; do
            while read -r why; do [ -n "$why" ] && flag "$why"; done < <(taskbar_dumps "$mode")
        done
    fi
    # Warnings only the confined run had.
    diff <(logs "$name" open | grep -E '\b(WARN|ERROR)\b' | sed -E 's/\x1b\[[0-9;]*m//g; s/^[0-9T:.Z-]+ +//' | sort -u) \
         <(logs "$name" confined | grep -E '\b(WARN|ERROR)\b' | sed -E 's/\x1b\[[0-9;]*m//g; s/^[0-9T:.Z-]+ +//' | sort -u) \
        | sed -n 's/^> /  warning when confined: /p' > "$OUT/$name.warnings"
    [ -s "$OUT/$name.warnings" ] && flag "warnings only when confined"
    # A blank window: the confined screenshot with almost no colours where
    # the open one has many (a white client on the desktop colour is 2).
    if [ -f "$OUT/$name.open.png" ] && [ -f "$OUT/$name.confined.png" ]; then
        oc=$(colours "$OUT/$name.open.png")
        cc=$(colours "$OUT/$name.confined.png")
        echo "  window: open $oc colours, confined $cc" | tee -a "$SUMMARY.tmp"
        blank_window "$oc" "$cc" && flag "a blank window when confined"
    fi
    if [ -n "$STRACE" ]; then
        refusals "$OUT/$name.open.strace" > "$OUT/$name.open.refused"
        refusals "$OUT/$name.confined.strace" > "$OUT/$name.confined.refused"
        comm -13 "$OUT/$name.open.refused" "$OUT/$name.confined.refused" > "$OUT/$name.refused-diff"
        expected=$EXPECTED
        [[ $name == *vulkan ]] && expected="$EXPECTED|$EXPECTED_GPU"
        grep -E "$expected" "$OUT/$name.refused-diff" > "$OUT/$name.expected" || true
        grep -vE "$expected" "$OUT/$name.refused-diff" > "$OUT/$name.blocked" || true
        [ -s "$OUT/$name.blocked" ] && flag "calls refused only when confined"
    fi
    [ "$verdict" = PASS ] || failed=1
    {
        echo "$name: $verdict${reasons[*]:+ (${reasons[*]})}"
        cat "$SUMMARY.tmp"
        if [ -s "$OUT/$name.blocked" ]; then
            echo "  refused only when confined:"
            sed 's/^/    /' "$OUT/$name.blocked" | head -40
        fi
        if [ -s "$OUT/$name.expected" ]; then
            echo "  expected refusals (kept, ADR-0111 addendum): $(wc -l < "$OUT/$name.expected")"
        fi
        head -20 "$OUT/$name.warnings"
    } >> "$SUMMARY"
    rm -f "$SUMMARY.tmp"
    echo "  $verdict${reasons[*]:+ (${reasons[*]})}"
done

echo
cat "$SUMMARY"
echo
echo "Logs in $OUT; please send summary.txt (and any *.blocked file)."
exit $failed
