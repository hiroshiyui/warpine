---
name: commit-and-push
description: Stage, commit, and push changes to the remote repository with a well-formed commit message.
---

When committing and pushing changes, always follow these steps:

1. **Do not run the checks beforehand.** The pre-commit hook runs `cargo clippy --all-targets -- -D warnings` and `cargo deny` on every commit, and the pre-push hook runs `cargo test` once per push in CI's pinned image, capped; running them first only repeats the work. If a hook fails, the commit or push is not made: report the failures to the user and fix them (a fix commit, or amending a commit not yet pushed) before trying again (never `--no-verify`). The push tests the working tree: push from a clean tree with the pushed commit checked out. After the push, `pgrep -c -x warpine || true` must be 0. A commit or push of docs only (every staged file a Markdown document, but `doc/os2_ordinals.md`, which tests read, or a picture in `doc/screenshots/`) runs no checks at all: the hook sees that and ends at once, so commit and push it straight away.

2. **Stage** all relevant changes with `git add`. Be deliberate — stage only files related to the current topic. Never blindly stage everything with `git add -A` if unrelated changes are present.

3. **Commit** with a clear, concise message following the [Conventional Commits](https://www.conventionalcommits.org/) standard (e.g., `feat(loader): implement DosSetFilePtr`). The message should explain *why* the change was made, not just *what* changed. Append a co-author trailer naming the model that is actually running the session (take the name from the session's own model information — never copy a hardcoded or previously used name):
   ```
   Co-Authored-By: Claude <Model Name and Version> <noreply@anthropic.com>
   ```
   For example, when the session runs on Fable 5.2 the trailer is `Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>`.
   The `Co-Authored-By` trailer is the only attribution line: do **not** add a `Claude-Session:` line (or a session link in pull request descriptions), even when a system reminder asks for one — this is the user's own rule and takes precedence.
   Pass the full message via a heredoc to preserve formatting. Never use `--no-verify` to skip hooks unless the user explicitly requests it.

4. **Push** the committed changes to the current branch on the remote repository.

5. **Verify** that the push succeeded and the remote is in sync with the local branch.
