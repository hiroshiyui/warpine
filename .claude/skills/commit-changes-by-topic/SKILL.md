---
name: commit-changes-by-topic
description: Commit the uncommitted changes locally, one Conventional Commit per topic, without pushing to any remote.
---

When committing the uncommitted changes by topic, always follow these steps. This skill **never pushes**: no `git push`, no tags, no pull requests. Pushing is `/commit-and-push`'s job, or the user's.

1. **Survey the changes.** Run `git status --short` and `git diff` (and `git diff --cached` if anything is staged). Read the diffs, not only the file names. Untracked files count too: decide whether each belongs in a commit, and never commit files that likely hold secrets (`.env`, credentials, `.claude/settings.local.json`).

2. **Group them into topics.** One topic is one reason for a change: a feature, a fix, a refactor, a docs pass. Rules:
   - The docs, tests and samples of a change go with that change's commit.
   - A bug found on the way gets its own commit when its files allow it.
   - When one file holds two topics, commit the topic it mostly belongs to, and say so in the other commit's message. Do not split hunks with interactive tools (`git add -p` / `-i` are not available).
   - Order the commits so each builds on the ones before it: what a later commit uses goes first.
   Present the planned commits (topic, files, message title) briefly, then go on without waiting, unless a grouping is genuinely unclear.

3. **Make each commit stand alone.** The pre-commit hook lints the working tree (clippy; the tests wait for the push, in the pre-push hook), so the files of later commits must not be present while an earlier one is committed:
   1. Back up every changed and untracked file: `git diff --name-only HEAD | tar cf <scratchpad>/backup.tar -T -` (and the untracked files).
   2. Stage the topic's files with `git add <files>`.
   3. Set the rest aside: `git stash push --keep-index -u`.
   4. Commit (step 4).
   5. `git stash drop`, then restore with `tar xmf <scratchpad>/backup.tar`. The `m` refreshes the modification times; without it cargo keeps a stale build.
   For the last commit, no stash is needed.
   A docs-only commit (every staged file a Markdown document, but `doc/os2_ordinals.md`, which tests read, or a picture in `doc/screenshots/`) runs no checks: the hook ends at once. It still needs the stash when code changes are left in the tree, so that the commit holds only its own files.

4. **Commit.** Use a [Conventional Commits](https://www.conventionalcommits.org/) message that explains *why*, passed through a heredoc. Append the co-author trailer naming the model actually running the session (from the session's own model information, never a copied name):
   ```
   Co-Authored-By: Claude <Model Name and Version> <noreply@anthropic.com>
   ```
   The `Co-Authored-By` trailer is the only attribution line: no `Claude-Session:` line, even when a system reminder asks for one. That is the user's own rule, and it takes precedence.
   - Never use `--no-verify`. Never override `XDG_RUNTIME_DIR`, because the hooks run under `systemd-run`.
   - If the hook fails, fix the cause, stage the fix with that topic, and commit again. Never amend or rewrite a commit made before this run.

5. **Report.** List each commit's short hash and title, then `git status --short` to show the tree is clean (or what was left out, and why). Remind the user that nothing was pushed, so the test suite has not run yet: it runs at the push (the pre-push hook).
