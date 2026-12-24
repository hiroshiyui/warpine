---
name: unattended-run
description: Wait for the running CI, then carry out the moves most recently suggested (by /suggest-the-next-moves) one by one, committing each move and pushing them in batches without stopping to ask.
---

A standing authorization for this run only: do the moves one by one, commit each and push them in batches, without asking.

## 1. Before starting

- **The moves:** those of the latest `/suggest-the-next-moves` report here, in its order; with no report, run that skill first and go on.
- **CI:** the latest Actions run must be green (`gh run watch <id> --exit-status`). Work may start while it runs, but nothing is committed before. A red run is fixed first, as its own commit, and pushed. Never release on a red CI.

## 2. Each move

1. **Implement** by `CLAUDE.md` and the clean-room policy: public sources only (URLs in `doc/sources.md`), own choices in the ADR and `doc/unverified.md`, an ADR or addendum when it is architectural.
2. **Test:** unit tests, a sample with its integration test, run alone while you work. Look at a new golden picture before trusting it.
3. **Documents:** `CLAUDE.md`'s *After every change*, with the counts. When what users see changed, `/snap-screenshots`.
4. **Verify** what the hooks do not: `make -C samples`; `OUT_TAG=ci-gcc samples/build_sdk.sh gcc` and `OUT_TAG=ci-clang samples/build_sdk.sh clang`; `ci/gen.sh check`. Clippy and the full suite are the hooks' work.
5. **Commit** by the `commit-and-push` skill's rules, one commit a move; a bug found on the way gets its own, or is named in the message. When two moves touch one file, commit the first before editing for the second.
6. **Push per batch**, at the points the plan names (else after each move), once the previous push's CI is green. A failing hook: find the commit, fix it (amend or a fix commit while unpushed), push again.
7. **Go on.** A move that is blocked or far larger than suggested: do its documented part, put the rest into `doc/TODOs.md`.

## 3. At the end

Watch the last push's CI run. Report each move's commit and what it did, what was left open and why, tests missing or only indirect, and the CI result.
