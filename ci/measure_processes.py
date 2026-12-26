#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""ci/measure_processes.py - what an OS/2 process costs the host.

    ci/measure_processes.py [--idle SECONDS] [--runs N]    # from anywhere

Prints, for the warpine of $WARPINE_BIN (default target/release/warpine,
then target/debug/warpine):
- start: wall time, CPU time and peak resident memory of a text program
  that writes one line and ends (samples/hello), of a WE one (we_hello) and
  of CMD.EXE /C, the median and the worst of N runs, each the first and
  only program of its session (it starts the session's helper);
- idle: CPU time and wake-ups a second, and resident memory, of each
  process of a waiting text program, a VIO window, a PM window and the
  Workplace Shell's desktop (the latter when `make -C apps` has built it).

The tests hold the same figures to budgets (ADR-0222: tests/integration.rs,
`idle_programs_use_almost_no_cpu`, `a_program_starts_within_its_budgets`);
this script shows how far below them they are.

Runs on SDL's dummy driver, with a scratch drive C and session, never the
user's. Needs KVM and the Open Watcom samples; a missing one is skipped.
"""
import argparse
import concurrent.futures
import os
import pathlib
import re
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
# How long a program gets to start before its idle use is measured.
SETTLE_S = 4


def environment(home, **extra):
    env = {k: v for k, v in os.environ.items() if not k.startswith("WARPINE_")}
    env.update(XDG_DATA_HOME=home, XDG_STATE_HOME=home, XDG_RUNTIME_DIR=home, SDL_VIDEODRIVER="dummy",
               SDL_AUDIODRIVER="dummy", RUST_LOG="error", WARPINE_COUNTRY="1", WARPINE_LANGUAGE="en_US", WARPINE_CODEPAGE="437",
               WARPINE_NOTIFICATIONS="desktop", WARPINE_HOST_FONTS="off", WARPINE_ANIMATIONS="off", WARPINE_SCALE="1", WARPINE_TEXT_SCALE="1",
               WARPINE_SETTINGS_FILE="/nonexistent/warpine-settings.toml", **extra)
    return env


def run_once(args, env, wanted):
    """Wall ms, CPU ms and peak resident MB of one run, None if it ended otherwise."""
    begin = time.monotonic()
    child = subprocess.Popen(args, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    _, status, use = os.wait4(child.pid, 0)
    wall = (time.monotonic() - begin) * 1000
    child.returncode = os.waitstatus_to_exitcode(status)
    if child.returncode != wanted:
        return None
    return wall, (use.ru_utime + use.ru_stime) * 1000, use.ru_maxrss / 1024


def start(binary, runs):
    print(f"{'start (' + str(runs) + ' runs)':24}{'wall ms':>16}{'CPU ms':>16}{'peak MB':>10}")
    # With the exit code each ends with.
    programs = [("hello.exe", ["samples/hello/hello.exe"], 0), ("we_hello.exe", ["samples/we_hello/we_hello.exe"], 7),
                ("CMD.EXE /C VER", ["CMD.EXE", "/C", "VER"], 0)]
    with tempfile.TemporaryDirectory() as home:
        env = environment(home, WARPINE_HEADLESS="1")
        for name, args, wanted in programs:
            if "/" in args[0] and not pathlib.Path(args[0]).exists():
                print(f"{name:24}not built")
                continue
            taken = [r for r in (run_once([binary, *args], env, wanted) for _ in range(runs)) if r]
            if not taken:
                print(f"{name:24}failed")
                continue
            wall, cpu, peak = zip(*taken)
            print(f"{name:24}{statistics.median(wall):8.0f} ≤{max(wall):6.0f}{statistics.median(cpu):8.0f} ≤{max(cpu):6.0f}"
                  f"{max(peak):10.0f}" + (f"  ({runs - len(taken)} of them failed)" if len(taken) < runs else ""))


def session_processes(home):
    """The pids of the warpine processes whose session is in `home`."""
    mark, found = f"XDG_RUNTIME_DIR={home}".encode(), []
    for entry in pathlib.Path("/proc").iterdir():
        try:
            if entry.name.isdigit() and mark in (entry / "environ").read_bytes().split(b"\0"):
                found.append(int(entry.name))
        except OSError:
            pass
    return sorted(found)


def threads(pid):
    """CPU ns and voluntary switches so far of each thread of `pid`."""
    use = {}
    try:
        for task in pathlib.Path(f"/proc/{pid}/task").iterdir():
            switches = re.search(r"^voluntary_ctxt_switches:\s+(\d+)", (task / "status").read_text(), re.M)
            use[task.name] = (int((task / "schedstat").read_text().split()[0]), int(switches[1]))
    except OSError:
        pass
    return use


def watch(binary, seconds, title, args):
    """The lines to print for one idle program, in a session of its own."""
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as home:
        if args[0] == "WPSHELL.EXE":
            made = subprocess.run(["make", "-s", "-C", "apps", "install", f"DRIVE_C={home}/warpine/drive_c"],
                                  stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            shell = pathlib.Path(home, "warpine/drive_c/WARPINE/SHELL/WPSHELL.EXE")
            if made.returncode != 0 or not shell.exists():
                return [f"{title}: not installed (make -C apps)"]
            args = [str(shell), *args[1:]]
        elif "/" in args[0] and not pathlib.Path(args[0]).exists():
            return [f"{title}: not built"]
        # A pipe that stays open: standard input that never has a key.
        child = subprocess.Popen([binary, *args], env=environment(home), stdin=subprocess.PIPE,
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            time.sleep(SETTLE_S)
            pids = session_processes(home)
            before = {pid: threads(pid) for pid in pids}
            time.sleep(seconds)
            lines = [title]
            for pid in pids:
                after = threads(pid)
                try:
                    words = pathlib.Path(f"/proc/{pid}/cmdline").read_text().split("\0")
                    # `--` ends Warpine's own options (ADR-0225).
                    command = [w for w in words[1:] if w != "--"][0]
                    rss = re.search(r"^VmRSS:\s+(\d+)", pathlib.Path(f"/proc/{pid}/status").read_text(), re.M)[1]
                except (OSError, IndexError, TypeError):
                    continue  # it ended meanwhile
                spent = [sum(now[i] - before[pid].get(t, (0, 0))[i] for t, now in after.items()) for i in (0, 1)]
                lines.append(f"  {command.rsplit('/', 1)[-1]:42}{spent[0] / 1e6 / seconds:10.2f}{spent[1] / seconds:10.0f}"
                             f"{len(after):9}{int(rss) // 1024:6}")
            return lines
        finally:
            # The whole session: the Shell runs in a process its services start.
            for pid in session_processes(home):
                try:
                    os.kill(pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            child.wait()


def idle(binary, seconds):
    print(f"\n{'idle (' + format(seconds, 'g') + ' s)':44}{'CPU ms/s':>10}{'wakes/s':>10}{'threads':>9}{'MB':>6}")
    programs = [("waiting threads", ["samples/idle_test/idle_test.exe"]), ("VIO window", ["CMD.EXE"]),
                ("PM window", ["samples/pm_shapes_test/pm_shapes_test.exe"]),
                ("the Shell's desktop", ["WPSHELL.EXE", "/DESKTOP"])]
    # At once: each has a session of its own, and an idle one disturbs no other.
    with concurrent.futures.ThreadPoolExecutor() as pool:
        for lines in pool.map(lambda p: watch(binary, seconds, *p), programs):
            print("\n".join(lines))


def main():
    parser = argparse.ArgumentParser(description="What an OS/2 process costs the host: start, memory, idle use.")
    parser.add_argument("--idle", type=float, default=10, metavar="SECONDS", help="how long to watch idle programs (0: not)")
    parser.add_argument("--runs", type=int, default=15, metavar="N", help="starts to measure (0: none)")
    options = parser.parse_args()
    if "WARPINE_BIN" in os.environ:
        os.environ["WARPINE_BIN"] = str(pathlib.Path(os.environ["WARPINE_BIN"]).resolve())
    os.chdir(ROOT)
    candidates = [os.environ["WARPINE_BIN"]] if "WARPINE_BIN" in os.environ else ["target/release/warpine", "target/debug/warpine"]
    binary = next((shutil.which(str(pathlib.Path(c).resolve())) for c in candidates if pathlib.Path(c).exists()), None)
    if not binary or not os.path.exists("/dev/kvm"):
        sys.exit(f"measure_processes.py: needs /dev/kvm and one of {', '.join(candidates)} (cargo build --release)")
    print(f"{binary}\n")
    if options.runs > 0:
        start(binary, options.runs)
    if options.idle > 0:
        idle(binary, options.idle)


if __name__ == "__main__":
    main()
