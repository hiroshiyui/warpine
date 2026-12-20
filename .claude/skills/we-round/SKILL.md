---
name: we-round
description: Run one round of an approved plan (by default the next round of the WE platform plan) step by step, one commit a step, a subagent's code review, one push, CI watched to green, a report, then stop. Use when the user starts a round.
---

Run **one round** of the approved plan, then stop. The argument names the round ("35", "the next round"); without one, take the next round the plan file in `~/.claude/plans/` has not marked done. Invoking this skill authorizes the round's commits and its one push; it authorizes no release and no later round.

## 1. Before any code

- **The plan:** read the round's section of the plan file, and the plan's own run rules. Where they differ from this skill, the plan wins.
- **The user's decisions:** a point the plan marks "the user decides" is asked now, each with a recommendation, before any code. Record the answers in the ADR the round writes.
- **CI:** the last push's Actions run must be green (`gh run list -L 1`). A red run is fixed first, as its own commit.
- **The tree:** clean, on `main`, in sync with `origin/main`.
- **A survey:** read the code the round touches before writing its first step. The plan's lists come from earlier rounds and may be stale. When the survey shows a step is wrong or far larger than planned, say so and adjust the steps before starting.
- **An ADR first** when the round changes a decision or makes a new one (next number, listed in `doc/adr/README.md`, Warpine's own choices in `doc/unverified.md`).

## 2. Each step

1. Implement it. Follow `CLAUDE.md`: public sources only (URLs in `doc/sources.md`), `unsafe` avoided, named constants.
2. Tests: unit tests, a sample line (ok / FAIL) with its integration test. A new parser of guest or file data gets a fuzz target.
3. Verify, in this order:
   - the step's unit tests by name;
   - the whole unit suite, `cargo test --bin warpine`, before the commit, never chained to it with `;`;
   - the integration tests of what the step touched (`SDL_VIDEODRIVER=dummy WARPINE_REQUIRE_HIGH_MEMORY=1 cargo test --test integration NAME`), the 32-bit tests of a handler shared by both widths too;
   - after a header changed: `ci/gen.sh write`, and `samples/build_we.sh -B` with `samples/build_sdk.sh gcc` to see what it breaks;
   - `tools/run_sample.sh` for a sample run by hand; look for `FAIL` and `skip` lines, and for processes left.
4. Commit: one Conventional Commit for the step, staging only its files, explaining why. Follow the `commit-and-push` skill's rules (the trailer, never `--no-verify`, no edits while a hook runs, the heredoc message sent again after a failed hook). Do not run clippy or the full suite beforehand: the hooks do.
5. A step that turns out blocked (no public source) or far larger than planned: do its documented part, put the rest into `doc/TODOs.md`, and go on.

## 3. The round's documents

One docs commit after the last step:
- the ADR's addendum for the round (what it did, what it left open and why);
- `CHANGELOG.md`, `CLAUDE.md`, the reference manual and the developer guide where their facts changed; finished lines removed from `doc/TODOs.md`;
- the test counts (`tools/test_counts.sh --write`, then the lines it lists);
- `ci/gen.sh` clean; `gen_compat render` when calls changed, `gen_arch render` for a new module.

## 4. Review

Start one subagent with the `code-review` skill over the round's commits (`git diff <first>^..HEAD`). Tell it:
- what each step meant to do, not what you concluded about it;
- **not to run** samples, the `warpine` binary, the integration tests, `cargo` or `make`: it reads.

Its report is not the user's word: check each finding against the code. Fix the confirmed ones in one commit of their own (`fix(...): close what the review of round N found`), with tests; say which findings were not taken and why.

## 5. Push and CI

- One push for the round, from a clean tree with the last commit checked out, after the previous push's CI is green. The pre-push hook runs the full suite once.
- A failing hook: find the commit, fix it (amend or add a fix commit while unpushed), push again.
- After the push: `pgrep -c -x warpine || true` is 0.
- Watch the Actions run to its end (`gh run watch <id> --exit-status`). A red run is fixed and pushed again before the report.

## 6. Report, then stop

Report briefly:
- each step's commit hash and what it did;
- what was left open, and why;
- tests that are missing or only indirect;
- the review's findings taken and not taken;
- the CI result.

Then **stop**. Mark the round done in the plan file and the plan's memory note. Do not start the next round, and do not release, until the user says so.
