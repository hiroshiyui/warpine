---
name: compact-disk-usage
description: Free disk space this project occupies. Lists the build caches and old CI images that can be made again, with their sizes and what removing each one costs, asks the user which to remove, then removes only those. Use when the disk is filling up or the user wants to clean up after Warpine. Never removes anything before the user has answered.
---

Three steps, always in this order: **list, ask, remove**. An argument may narrow the list ("only target", "at least 50 GB"); it is not the permission.

## 1. List (read-only)

```bash
.claude/skills/compact-disk-usage/disk.sh list
```

It names everything of the project that can safely go: cargo's build folders, the compiler cache, the pre-push suite's build, the GCC / clang samples and CI images no longer used. If it says that something is at work in the tree, tell the user and wait for that to end: do not stop it, and do not work around the refusal.

Look too at this session's own scratch folder (`$CLAUDE_JOB_DIR/tmp`, `du -xsh "$CLAUDE_JOB_DIR"/tmp/* | sort -rh | head`). Old build folders and copies of the tree there are often the largest of all. List what is no longer needed. Before listing a copy of the tree, check that it has no work that is neither in git nor in the tree.

## 2. Ask

Show the user one table: item, size, what it costs to make it again, largest first, with the space free now and what removing all of it would free (`target/debug` already counts `target/debug/incremental`). Say which you recommend: the largest that are cheap to make again, `target/debug/incremental` first.

Then ask which to remove, with AskUserQuestion (multiSelect) where there is one. Small items may be one choice together, named in its description. **Remove nothing without an answer**: no answer, or an unclear one, means no. An earlier permission does not count for this run.

## 3. Remove

Pass the items the user chose, as `list` printed them, and no others:

```bash
.claude/skills/compact-disk-usage/disk.sh remove target/debug/incremental target/ci
```

It checks each one again (on the list, ignored by git, no symbolic link, nothing at work) and removes nothing when one of them is refused. Scratch folders of this session are removed with `rm -rf` and their literal paths, one by one. Never go around a refusal with `rm`: report it.

## 4. Report

What was removed, the space free before and after, and what will be slow the next time (a full build, the next push).

## Never listed, never removed

- Anything git tracks, and untracked files it does not ignore.
- `doc/references/`: ignored by git, but nothing can bring it back.
- `fuzz/corpus/` and `fuzz/artifacts/`: what long fuzzing runs found.
- `vendor/`, `sdk/build/` and the built `*.exe` / `*.dll` of `samples/` and `apps/`: small, and without them tests are skipped or fail.
- The user's drive C, profile and settings (`~/.local/share`, `~/.config`), and `.local/`.
- What belongs to others: `~/.cargo`, `~/.rustup`, other projects' images and volumes (no `podman system prune`, no `cargo clean` elsewhere), other Claude sessions' folders. If these are large, say so and leave them to the user.
