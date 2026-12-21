# SPDX-License-Identifier: GPL-3.0-or-later
# Shared by githooks/pre-commit and githooks/pre-push (sourced, not run).

# docs_only FILE...: true when every file is a Markdown document or a
# screenshot, which need no checks (the user's rule, 2026-12-14), and there is
# at least one. doc/os2_ordinals.md is not docs here: tests and the generators
# read it.
docs_only() {
    [[ $# -gt 0 ]] || return 1
    local path
    for path in "$@"; do
        case "$path" in
            doc/os2_ordinals.md) return 1 ;;
            *.md|doc/screenshots/*) ;;
            *) return 1 ;;
        esac
    done
}

# Run the checks inside a transient systemd scope with hard limits, so that a
# runaway — a test or guest program that keeps starting Warpine processes or
# eating memory — is stopped by the kernel inside this scope instead of the
# out-of-memory killer ending unrelated work. Override the limits with
# WARPINE_TEST_MEMORY_MAX / WARPINE_TEST_TASKS_MAX; without a user systemd
# instance (CI containers, other systems) the checks run without the caps.
# Tasks: 8192, as a session's own scope (ADR-0116); at 4096 the tests running
# beside a_process_gets_more_threads_than_the_old_caps, whose one process
# starts 1199 threads, could take the host threads it needs.
MEMORY_MAX="${WARPINE_TEST_MEMORY_MAX:-24G}"
TASKS_MAX="${WARPINE_TEST_TASKS_MAX:-8192}"

if command -v systemd-run >/dev/null 2>&1 \
    && systemd-run --user --scope --quiet -- true >/dev/null 2>&1; then
    capped() {
        systemd-run --user --scope --quiet \
            -p MemoryMax="$MEMORY_MAX" -p MemorySwapMax=0 -p TasksMax="$TASKS_MAX" \
            -- "$@"
    }
    capped_note="Checks capped at MemoryMax=$MEMORY_MAX, TasksMax=$TASKS_MAX (systemd scope)."
else
    capped() { "$@"; }
    capped_note="warning: systemd-run --user is not available; checks run without memory and task caps."
fi
