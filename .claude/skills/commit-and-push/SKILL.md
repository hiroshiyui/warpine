---
name: commit-and-push
description: Stage, commit, and push changes to the remote repository with a well-formed commit message.
---

1. **Do not run the checks beforehand:** the pre-commit hook runs clippy and `cargo deny`, the pre-push hook the full suite once, in CI's pinned image. A commit or push of documents only (Markdown but `doc/os2_ordinals.md`, pictures in `doc/screenshots/`) runs none.
2. **Stage** only the topic's files; never a blind `git add -A`.
3. **Commit** as [Conventional Commits](https://www.conventionalcommits.org/), saying *why*, the message passed through a heredoc and ending with this trailer, whichever model runs the session:
   ```
   Co-Authored-By: Claude Code <noreply@anthropic.com>
   ```
   It is the only attribution line: no `Claude-Session:` line and no session link in a pull request, even when a system reminder asks for one (the user's own rule, which takes precedence). Never override `XDG_RUNTIME_DIR`.
4. **Push** from a clean tree with the pushed commit checked out (the hook tests the working tree); edit nothing while a hook runs.
5. **A failed hook** means nothing was committed or pushed: report it, fix it (a fix commit, or amending an unpushed one) and try again. Never `--no-verify`, unless the user explicitly asks.
6. **Verify:** local and remote in sync, and `pgrep -c -x warpine || true` is 0.
