---
name: commit-and-push
description: Stage, commit, and push changes to the remote repository with a well-formed commit message.
---

When committing and pushing changes, always follow these steps:

1. **Run tests and lint** with `cargo test` and `cargo clippy --all-targets -- -D warnings`. Ensure all tests pass and there are zero clippy warnings. If either fails, stop and report the failures to the user — do not proceed with staging or committing until both are clean.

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
