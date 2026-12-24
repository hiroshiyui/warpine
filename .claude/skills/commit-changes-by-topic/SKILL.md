---
name: commit-changes-by-topic
description: Commit the uncommitted changes locally, one Conventional Commit per topic, without pushing to any remote.
---

This skill **never pushes**: no `git push`, no tags, no pull requests.

1. **Survey:** `git status --short`, `git diff`, `git diff --cached`. Read the diffs, not only the names. Decide on each untracked file; never commit likely secrets (`.env`, credentials, `.claude/settings.local.json`).
2. **Group by topic:** one reason for a change each.
   - A change's docs, tests and samples go with it; a bug found on the way gets its own commit when its files allow.
   - A file with two topics goes with the one it mostly belongs to, and the other commit's message says so (no `git add -p` / `-i` here).
   - What a later commit uses goes first.

   Show the planned commits briefly, then go on without waiting, unless a grouping is genuinely unclear.
3. **Each commit stands alone:** the hook lints the working tree, so later commits' files must be out of it. For every commit but the last:
   1. back up all changed and untracked files (`git diff --name-only HEAD | tar cf SCRATCH/backup.tar -T -`, and the untracked ones);
   2. `git add` the topic's files, then `git stash push --keep-index -u`;
   3. commit;
   4. `git stash drop`, then `tar xmf SCRATCH/backup.tar` (`m` renews the times; without it cargo keeps a stale build).
4. **Commit** by the rules of the `commit-and-push` skill (message, trailer, hooks). After a failed hook, fix the cause within that topic and commit again; never rewrite a commit made before this run.
5. **Report** each commit's hash and title, `git status --short`, what was left out and why, and that nothing was pushed, so the suite has not run yet.
