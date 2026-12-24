---
name: release-engineering
description: Manage the full software release process, including version bumps, changelogs, Git tags, and GitHub releases.
---

In this order; each step waits for the one before.

0. **Review:** run the `code-review` skill on `git diff $(git describe --tags --abbrev=0)..HEAD` and show the user its findings. A correctness or security finding, or a failing check, blocks the release until fixed or explicitly accepted. The last push's CI must be green: never release on a red one.
1. **Clean build:** `cargo clean && cargo build`, `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo audit`, `cargo deny check`. Any failure stops the release. An advisory is ignored only in `deny.toml`, with a written reason.
2. **Version:** classify the commits since the last tag by [Semantic Versioning](https://semver.org/), recommend major, minor or patch, and wait for the user's word.
3. **Bump** `version` in `Cargo.toml`; `cargo check` renews `Cargo.lock`.
4. **`CHANGELOG.md`:** a new entry at the top ([Keep a Changelog](https://keepachangelog.com/): Added, Changed, Fixed, Removed, Security).
5. **Commit** the three files as `chore: release vX.Y.Z` (trailer: the `commit-and-push` skill).
6. **Tag:** `git tag -a vX.Y.Z -m "vX.Y.Z"`, then push the commit and that tag.
7. **GitHub:** once that push's CI is green, `gh release create vX.Y.Z --title "vX.Y.Z" --notes "…"` with the changelog's section (`--notes`, not `--body`).
