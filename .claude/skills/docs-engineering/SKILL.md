---
name: docs-engineering
description: Audit and update all project documentation to stay in sync with the current development status.
---

With an argument, do what it asks, by the steps it needs. Without one, do the whole pass.

1. **Survey:** `git log --oneline` since the last documentation pass, and the diffs. Trust the code, not the commit messages: note what is new, changed or gone.
2. **Audit** each document against the code, and correct what no longer holds:
   - `README.md` (features, prerequisites, build), `CHANGELOG.md` (`[Unreleased]` covers every notable commit), `samples/README.md`;
   - `CLAUDE.md`: what every session needs, kept short; the rules for one part are in `.claude/rules/`, whose `paths:` say when they are loaded, and `CLAUDE.md` names each file;
   - the manuals and `doc/unverified.md` say what is: no "round nine", "code review of …" or addendum dates, the ADR's number is enough;
   - `doc/developer_guide.md` (how it is built), `doc/reference_manual.md` (what the APIs do);
   - `doc/adr/`: a decision without a record gets one, a changed one a record that supersedes it; the index in `doc/adr/README.md` holds each record's title and status only;
   - `doc/TODOs.md`, item by item: finished ones go, their rationale first saved in a manual when it is not obvious;
   - `doc/unverified.md`, `doc/sources.md`; comments in the modules touched.
3. **Numbers:** `tools/test_counts.sh --check` (`--write` rewrites `CLAUDE.md`'s line and lists the others to edit by hand); entry points from `warpine --compat`.
   Then `tools/doc_lines.py` over the changed documents: it breaks long lines, which a search would show whole.
4. **Generated parts:** `ci/gen.sh check`, and `write` when stale.
   - A name mismatch from `validate-doc`: fix `targets/os2api.def` when it is wrong, else add a `# NOTE:` there. `doc/os2_ordinals.md` is a snapshot of Open Watcom's import library: never add Warpine's own ordinals to it.
   - The architecture diagram (ADR-0021): a module goes into its layer in `doc/architecture/layers.toml`, also reviewed when a service, zone or flow changed; after `gen_arch -- render` look at `warpine.png` and commit the four files together.
5. **Commit** by the `commit-and-push` skill's rules, one topic a commit. Push only when the user asked for it.
