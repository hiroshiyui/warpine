---
name: suggest-the-next-moves
description: Suggest the best next work items for Warpine. By default, pick the moves that follow from what was done recently; with an argument, find items matching the user's request (an area, a goal, a size). Read-only — proposes, never starts the work.
---

Suggest what to do next. Propose only; do not edit files, commit or start any item until the user picks one.

## 1. Work out what was asked

- **No argument (the default):** the next moves that follow from the work done recently — continuing a plan, finishing what an item left open, or unblocking what it made possible.
- **With an argument:** find items matching it. It can name an area ("PM controls", "16-bit", "SOM"), a goal ("what helps Open Watcom samples run"), a size ("small ones"), or a kind ("security", "docs", "tests"). Rank by how well each item matches, then by the criteria below.

## 2. Gather the context (read, do not change)

- **Recent work:** `git log --oneline -25` and the `[Unreleased]` section of `CHANGELOG.md`: what landed, and which follow-ups the entries and their ADRs name ("next", "not yet", "until …").
- **Open work:** `doc/TODOs.md`, item by item. Note which items are blocked (🚧, "on hold", "no public source") — they are not candidates unless the user asks about blockers.
- **Plans:** the newest plan file in `~/.claude/plans/` if one exists, and the memory index (`MEMORY.md`) for project notes such as where work paused.
- **Decisions in flight:** ADRs with status Proposed, and ADR "Next" or "Consequences" lines naming follow-up work.
- **Health:** `gh run list -L 3` — a red CI comes first, before any new work.
- For a requested area, also search the code and docs for it (`grep -rn`, the reference manual's section for it) to find gaps not yet in the TODOs.

## 3. Rank the candidates

Prefer, in this order:
1. Anything broken: red CI, failing tests, a regression the last change introduced.
2. Follow-ups the recent work made possible or left half-done (the default mode's core).
3. Foundations that unblock several other items.
4. Items backed by public documentation (the spec-equivalent principle, ADR-0004 addendum) over items needing an own design; an item needing an ADR first says so.
5. Smaller, self-contained items over large ones, when the value is similar.

Skip items that need proprietary IP or binary-only facts (the clean-room policy), and say so if the user asked about one.

## 4. Report

Give **3 to 5 moves**, best first. For each:
- **What** — one line, concrete (the calls, files or behaviour).
- **Why now** — what it follows from or unblocks; cite the commit, TODO line or ADR.
- **Size** — small / medium / large, and whether an ADR is needed first.
- **Sources** — the public documents it would follow, or "own design" (then unverified).

End with one recommendation and ask which to start. Keep it short: the user reads it to decide, not to learn the whole backlog.
