---
name: docs-engineering
description: Keep the project's documentation true, readable and cheap to load. Audits the documents against the code, updates them, and always denoises what it works on, to save context and tokens without losing a fact. Use when the user wants documents updated, checked, compacted, cleaned up or made easier to read.
---

With an argument, do what it asks, by the steps it needs. Without one, do the whole pass. Either way, step 3 is part of the work, and new text is written without noise from the start.

**Denoising is there to save context:** a model reads these documents in every session, and pays for each line that a load or a search brings along. So a document is good when the answer is found with few tokens read. Two limits hold: every statement stays **valid** (a wrong or missing one costs more, in searches and mistakes, than it saved), and the text stays **readable** (whole sentences, no private shorthand).

## The pass

1. **Survey:** `git log --oneline` since the last documentation pass, and the diffs. Trust the code, not the commit messages: note what is new, changed or gone.
2. **Audit** each document against the code, and correct what no longer holds:
   - `README.md` (features, prerequisites, build), `CHANGELOG.md` (`[Unreleased]` covers every notable commit), `samples/README.md`;
   - `CLAUDE.md`: what every session needs, kept short; the rules for one part are in `.claude/rules/`, whose `paths:` say when they are loaded, and `CLAUDE.md` names each file;
   - `doc/developer_guide.md` (how it is built), `doc/reference_manual.md` (what the APIs do);
   - `doc/adr/`: a decision without a record gets one, a changed one a record that supersedes it; the index in `doc/adr/README.md` holds each record's title and status only;
   - `doc/TODOs.md`, item by item: finished ones go, their rationale first saved in a manual when it is not obvious;
   - `doc/unverified.md`, `doc/sources.md`; comments in the modules touched.
3. **Denoise** every section read or changed in step 2, by the rules below. In a whole pass, also the most expensive ones (*Where the tokens go*); what is too much for one pass is named in the report.
4. **Numbers and lines:** `tools/test_counts.sh --check` (`--write` rewrites `CLAUDE.md`'s line and lists the others to edit by hand); entry points from `warpine --compat`.
   Then `tools/doc_lines.py` over the changed documents: it breaks long lines, which a search would show whole.
5. **Generated parts:** `ci/gen.sh check`, and `write` when stale.
   - A name mismatch from `validate-doc`: fix `targets/os2api.def` when it is wrong, else add a `# NOTE:` there. `doc/os2_ordinals.md` is a snapshot of Open Watcom's import library: never add Warpine's own ordinals to it.
   - The architecture diagram (ADR-0021): a module goes into its layer in `doc/architecture/layers.toml`, also reviewed when a service, zone or flow changed; after `gen_arch -- render` look at `warpine.png` and commit the four files together.
6. **Commit** by the `commit-and-push` skill's rules, one topic a commit, denoising apart from new content. Push only when the user asked for it.

## Where the tokens go

`.claude/skills/docs-engineering/docs.sh cost` measures it. Work in this order: what is loaded most often first, not what is longest.

1. **Every session:** `CLAUDE.md` and each skill's `description`. A line there must be needed by most sessions; one for a single part goes into `.claude/rules/`, a detail into a manual.
2. **Every use:** `.claude/rules/*.md`, each `SKILL.md`.
3. **Every search** shows whole lines. `tools/doc_lines.py` breaks paragraphs, not tables: a cell with sentences in it becomes a list.
4. **Every look-up** reads a whole section. One over about 8 KB is split under headings that name what a reader looks for (a call, a file, a topic), each understood without the others.

## How to denoise

One section at a time: read it whole, then the code it describes, then rewrite it. No mass replacement by a script: it cannot tell a date that is noise from one that is a fact.

**Noise, to remove:**
- **history in a manual:** "round nine", "code review of …", addendum dates, "used to", "now also", "no longer". Say what is. The ADR's number is enough for the why, git has the rest;
- **the same fact twice:** it stays where its reader looks for it, and the other place links there;
- **what the code, a table or a generated part says better:** lists of functions, copied constants, a walk through the source;
- **empty words:** announcements ("this section describes"), "note that", "simply", praise, a summary of what was just said;
- **detail for nobody:** steps of a debugging session, rejected attempts (they belong in the ADR), an example beside a clearer one;
- **finished or dead items,** links to what is gone.

**Never noise, whatever its length:**
- error codes, limits, defaults, units, ordinals, names of calls, files and variables, commands;
- conditions and exceptions: "only when", "unless", "for WE programs too". Dropping one makes a shorter sentence that is wrong;
- warnings, security rules, lock orders, and the reason for something that looks odd;
- `unverified` marks, `TODO(unverified)`, sources with their URLs, licences and attributions;
- what is not supported or not tested.

**Left as they are:** accepted ADRs and their addenda (records of their time; a wrong link may be mended), released sections of the changelog and `doc/changelog/`, generated parts, quotations, `doc/os2_ordinals.md`. `doc/unverified.md` may lose its history, not an entry.

**Readable** means:
- the point first, then its conditions; one idea a sentence, whole sentences. Cut words the reader does not need, not the articles and verbs that hold a sentence together;
- plain words, and one name for one thing: those of `doc/glossary.md`. An abbreviation is written out at its first use;
- steps as a numbered list, parallel facts as bullets or a table, reasoning as a paragraph;
- a heading that says what is under it.

**A statement found wrong or doubtful** is checked in the code and corrected. If neither the code nor a source settles it, it stays, and the report names it: never delete a claim because it is hard to check.

**Prove that nothing was lost,** before the commit:
- `docs.sh lost FILE…` lists the names, links and ADR numbers that are gone: each needs a reason.
- Read `git diff --word-diff` once as somebody who knows only the new text: is every condition, limit and reason still said, here or where the text links to?
- A heading renamed or moved: `git grep -n '#its-old-anchor'`, and mend the links.
- Tests and generators read some documents: `git grep -ln 'FILE.md' -- src tests tools ci`, and step 5.

**Report:** what it saves, apart for what every session loads, for the longest lines and sections, and in all (bytes before and after; about four bytes of English make a token, an estimate); what was moved where; statements corrected, and those that could not be settled.
