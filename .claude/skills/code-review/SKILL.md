---
name: code-review
description: Perform a structured code review of staged or recently changed Warpine source files, covering correctness, security, test coverage, clean-room compliance, and documentation hygiene.
---

Review, report, and change nothing until the user (or the skill that called this one) says which findings to act on.

## 1. Scope and checks

- Review the files, commits or PR named; else `git diff HEAD`, or `git diff main...HEAD` on a branch. Leave out generated files (`target/`, `font_unifont*.bin`, generated tables) and `vendor/`.
- Clippy runs at each commit and the full suite at the push: do not repeat them for commits that passed. For uncommitted work run `cargo clippy --all-targets -- -D warnings` and the touched modules' tests, unless told only to read. Report failures first.
- `CLAUDE.md` holds the project's rules (guest pointers, lock order, unsafe, overflow, sandbox, tests): a change that breaks one is a finding.

## 2. What to look for

- **Correctness:** behaviour and error codes as the public references and `doc/` say (OS/2 codes, not errnos; result in EAX, set on every path); new calls in `targets/os2api.def` and their dispatcher (`ci/gen.sh check`); guest strings decoded by the process's codepage, never `from_utf8_lossy`; handles, reference counts and guest allocations released on error paths too; a handler shared by both widths right at both.
- **Security** (`[SECURITY: Critical/High/Medium/Low]`; the threat is a hostile guest escaping the hypervisor or its sandbox):
  - guest addresses only through the bounds-checked accessors, Warpine's own structures only through `system_*`;
  - guest- or client-given lengths, counts and indexes capped before allocation, copy or lookup; arithmetic on them `checked_*` / `saturating_*`;
  - paths only through the drive's root descriptor; no host path, environment or socket reaches a guest;
  - KVM results checked; API traps honoured only from ring 3; desktop, bus and input-service clients not trusted;
  - each `unsafe` needed, small, with a true `// SAFETY:` comment.
- **Tests:** success and main error path of each new call; a sample line with an integration test; a fix's test that fails on the old code; a fuzz target for a new parser; assertions on behaviour, not only on having run.
- **Clean room:** no proprietary binaries or disassembly; sources in `doc/sources.md`, own choices in `doc/unverified.md`; ported code's licence checked.
- **Smells** (`[SMELL]`): dead or duplicated code (3+ times), `#[allow]` over a real problem, functions past ~60 lines or nested deeper than 3, boolean switches, misleading names, swallowed errors, `unwrap` on guest or external input, magic numbers, `println!` in production paths, a lock held across a wait or taken out of order, a guest pointer kept past its call without a stand-in, business logic in `mod.rs` or `vcpu.rs`.
- **Documents:** `CHANGELOG.md`, `CLAUDE.md`, the manuals, `doc/TODOs.md`, counts and inline comments match the change.

## 3. Report

Findings by category, worst first: file and line (a link), what is wrong with the input or state that shows it, and a concrete fix. Say which are confirmed and which suspected. End with the count per category (Correctness, Security, Tests, Clean room, Smells, Documents), `✓ Clean` where there are none.
