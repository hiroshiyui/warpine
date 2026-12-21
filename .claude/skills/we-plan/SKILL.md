---
name: we-plan
description: Plan work on WE (Warpine Executable), the 64-bit platform with an OS/2-style API, and its relevant topics. Surveys the open WE work, then writes or extends the WE plan as rounds that /we-round can run. Use when the user wants to plan, re-plan or review the plan for WE. Plans only — never starts the work.
---

Plan work on **WE (Warpine Executable), a 64-bit platform with an OS/2-style API**, and its relevant topics. The argument narrows the plan ("sockets", "the Rust crates", "two small rounds"); without one, plan what best serves WE next.

This skill plans only: no code, no commits, no push, no change to `doc/TODOs.md`. The one file it writes is the plan. `/we-round` runs a round once the user has approved it and starts it.

## 1. Scope

- **In:** the WE format and `lx-link --we`; the call boundary; memory past 4 GB; pointer-sized types; calls into the program; WE's SDK, C / C++ / Rust toolchain and debugging; TCPIP64; WE DLLs and packages; WE's tests, fuzz targets and documents; programs ported to WE as proof.
- **Relevant topics:** work elsewhere (PM, SOM, the kernel, graphics, networking) when a WE program needs it or it changes the WE contract. Say in one line why it matters to WE.
- **Out:** work that serves only 32-bit or 16-bit programs. Name it as left out rather than slipping it in. A change to a handler both widths share is in, with its 32-bit tests.
- WE is never called "64-bit OS/2".

## 2. Gather the context (read, do not change)

- **The current plan:** the newest WE plan in `~/.claude/plans/` (find it by its title, not its file name) and the memory note `we-platform-plan`: rounds done, rounds left, the user's decisions, the run rules.
- **Open work:** `doc/TODOs.md`'s WE section, then the lines elsewhere in it that name WE; the blockers section.
- **Decisions:** ADR-0179, 0180, 0187, 0210, 0213 (its addenda say what each round left open) and 0214; every ADR still Proposed that touches WE.
- **The contract:** the reference manual's chapter *The WE Platform*; `doc/unverified.md`.
- **Recent work:** `git log --oneline -25`, `[Unreleased]` in `CHANGELOG.md`, `git status` (a round may be in progress), and `gh run list -L 3`.
- **The code:** check each candidate against the source before planning it. TODO lines and old plans go stale: drop what is already done, and correct what is described wrongly.

## 3. Choose and order

Prefer, in this order:
1. Anything broken: a red CI, a regression, a line in `tests/we_area_gaps.txt`.
2. Safety and isolation of the guest boundary.
3. Limits a WE program's author must know about today, and foundations that unblock other items.
4. Behaviour proven only indirectly, or not at all.
5. New capability, backed by public documentation before own designs.

Leave out what needs proprietary IP or binary-only facts (the clean-room policy). An item without a public source needs an ADR for Warpine's own design first, marked unverified.

## 4. Write the plan

- **Where:** a round already in progress keeps its section unchanged. Extend the current WE plan file with new rounds, numbered on from its last one; start a new file only when the user asks or no WE plan exists. Where the session names another file for a plan under review, write the draft there and move it into the WE plan once approved.
- **Keep** the plan's context, run rules and the user's recorded decisions. Changing or dropping an approved round is a proposal the user confirms, never a silent edit.
- **Each round** fits one `/we-round` run (about three to six steps, one commit each) and has:
  - a title and its goal: what a WE program can do afterwards, or need no longer care about;
  - its steps: the files or calls each touches, and the test that would fail if it came back undone;
  - an ADR or new fuzz target where one is needed, and its public sources;
  - what it depends on, and its size (small / medium / large);
  - points marked **the user decides**, each with options and a recommendation.
- End with what was left out, and why.
- Mark the new rounds *proposed* until the user approves them.

## 5. Report, then stop

Give the plan's path, one line per proposed round, the decisions the user has to make, and which round to start with. Do not repeat the plan in full. Then **stop**: approving the plan does not start a round. The user does that with `/we-round`.

Once the user approves, remove the *proposed* marks and update the memory note `we-platform-plan` (rounds planned, decisions made).
