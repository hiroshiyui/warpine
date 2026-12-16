---
name: unattended-run
description: Wait for the running CI, then carry out the moves most recently suggested (by /suggest-the-next-moves) one by one, committing each move and pushing them in batches without stopping to ask.
---

Wait for the final CI run, then do the suggested moves one by one, commit each move and push them in batches, without stopping. This is a standing authorization for this run only: commit and push finished moves without asking.

## 1. Before starting

- **The moves:** the 3 to 5 moves of the latest `/suggest-the-next-moves` report in this conversation. Do them in the order that report recommended (else best first). If there is no such report, run `/suggest-the-next-moves` first, then go on without asking.
- **CI:** wait for the latest GitHub Actions run (`gh run list -L 1`, `gh run watch <id> --exit-status`). Work on the first move may start while it runs, but nothing is committed until it is green.
  - If it is red, fix that first, as its own commit, and push it.
  - Never release on a red CI.

## 2. Each move

1. **Implement it.** Follow CLAUDE.md and the clean-room policy:
   - public sources only, their URLs in `doc/sources.md` (the README's Sources names the main ones);
   - Warpine's own choices marked unverified, in their ADR and in `doc/unverified.md`;
   - an ADR or addendum when the move is architectural.
2. **Test it.** Unit tests, an Open Watcom sample (ok/FAIL lines) and its integration test. Look at any new golden picture before trusting it.
3. **Update the docs.**
   - `README.md`, `CHANGELOG.md`, `CLAUDE.md`, `doc/*.md` and `samples/README.md`;
   - remove finished items from `doc/TODOs.md`;
   - update the test counts;
   - when the move changes what users see (icons, pointers, controls, a new visible feature), recapture the affected README screenshots with `/snap-screenshots`, look at each, and embed them.
4. **Verify** (clippy is left to the pre-commit hook, on every commit, and the full suite to the pre-push hook, once per push, in CI's pinned image, capped: never run them beforehand as well; docs only run none, the hooks ending at once).
   - `make -C samples`;
   - `OUT_TAG=ci-gcc samples/build_sdk.sh gcc` and `OUT_TAG=ci-clang samples/build_sdk.sh clang`;
   - `gen_api check` / `check-headers` (`gen_arch render` for a new module, `gen_compat render` when APIs change);
   - a test you added or changed, alone (`cargo test --test integration NAME`), while you work on it.
5. **Commit and push.**
   - One Conventional Commit per move, explaining why. A bug found on the way gets its own commit, or is named in the move's message.
   - Stage only that move's files: when two moves touch the same file, commit the first before editing for the second.
   - Never use `--no-verify`, and never override `XDG_RUNTIME_DIR`.
   - Follow the user's rules on attribution lines.
   - A failing pre-commit hook (clippy, cargo deny) means the move is not done: fix it and commit again.
   - **Push per batch**, not per move: at the batch points the plan names (else after each move). The pre-push hook runs the full suite once for the batch, so push from a clean tree with the batch's last commit checked out, and wait for the previous push's CI to be green first.
   - A failing pre-push hook: find the failing commit, fix it (amending or adding a fix commit while the batch is unpushed), and push again. After the push, `pgrep -c -x warpine || true` must be 0.
6. **Go on with the next move.** If a move turns out blocked (no public source, proprietary IP) or far larger than suggested, do its documented part, record the rest in `doc/TODOs.md`, and go on.

## 3. At the end

Watch the CI run of the last push. Report briefly:
- each move's commit hash and what it did;
- what was left open, and why;
- tests that are missing or only indirect;
- the CI result, or that it is still running.
