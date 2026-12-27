---
name: code-refactoring
description: Refactor Warpine's code for readability and maintainability by well-known practices (small behaviour-preserving steps, Fowler's code smells and refactorings, clear names, single responsibility), with tests before and after each step. With an argument, refactor that file, module, function or smell; without one, survey the code, propose the best candidates and ask. Use when the user wants code cleaned up, split, simplified, deduplicated or made easier to maintain. Never changes behaviour.
---

Refactoring changes the structure of code, **never what it does**: what a guest program, a file on disk, a protocol or the user sees stays the same, error codes and log lines tests read included. A bug found on the way is not fixed inside a refactoring: report it, and fix it separately when the user agrees.

**The user's approval of a target covers its whole flow:** the steps, their commits, the push, the test suites and the CI run, without asking again. It covers that target only: no other one, no fix of a bug found on the way, no release. Until a target is approved (a survey's proposals are not), nothing is changed.

## 1. Choose the target

- **With an argument:** that file, module, function, area or kind of smell, and no more than it.
- **Without one:** survey, change nothing, and propose 3 to 5 candidates, best first: where, which smell, which refactoring, what gets better, size and risk. Ask which to do.
  - Prefer code that is both hard to read and often changed: `git log --since='3 months ago' --name-only --format= -- src sdk apps | sort | uniq -c | sort -rn | head -30`, against the longest files and functions.
  - Leave alone what is ugly but stable and rarely read. A long table or a long `match` that only dispatches is no smell.
- **The tree must be quiet:** look at `git status`. Do not mix a refactoring into other uncommitted changes of the same files: say so and ask. Do not start one in the middle of a `/we-round`.

## 2. Understand it first

- Read the whole target, its callers and its tests, then the ADR and the manual's section about it. A construct that looks odd often has a written reason (a lock order, a guest trap, an unverified OS/2 behaviour): keep the reason and its comment.
- **Tests are the safety net.** Find those that cover the target and run them: they must pass before anything changes. Where the behaviour to keep has none, write tests that pin what the code does now, first.

## 3. The smells, and what helps

| Smell | Refactoring |
|---|---|
| Long function, sections marked by comments | Extract Function, named after what it does |
| Deep nesting | Guard clauses with an early return, `let … else`, `?` |
| Large module with several concerns | Extract Module, one responsibility each |
| The same logic in three places | One helper. Two alike places may stay: a wrong abstraction costs more than a repetition |
| Long parameter list, values that always travel together | Introduce a parameter struct |
| Boolean parameter that switches behaviour | An enum, or two functions |
| Plain integers for handles, ids, units, states | A newtype or an enum, so that a wrong state cannot be written |
| Magic number or string | A named constant, with its source |
| Unclear or misleading name | Rename, in the words of `doc/glossary.md` and the OS/2 references |
| Dead code, unused parameter, stale `#[allow]` | Delete it: git remembers |
| Comment that repeats the code | Clearer code. Keep comments that say **why** |
| Temporary mutable state | A smaller scope, an iterator, a returned value |
| Layers reaching into one another | Move the function to the data it works on |

Judge each step by the next reader: is it easier to understand, change and test? KISS and YAGNI win over patterns: no trait with a single implementor, no generic with a single use, no layer "for later". Fewer lines are not the goal.

## 4. Warpine's own rules

`CLAUDE.md` holds. What a refactoring breaks most easily:
- **Lock order** and how long a lock is held: an extracted function must not take, keep or drop a lock differently.
- **The guest boundary:** pointers stay `GuestPtr`s, lengths stay checked before use, `checked_*` arithmetic stays, a check stays before the use it guards. Both widths go through one handler.
- **`unsafe`** never grows. Less of it, or a smaller block behind a safe function, is a good refactoring.
- **What other tools read:** ordinals, `targets/os2api.def`, generated files (change the generator, not its output), the tables of WE places, messages of the desktop and input protocols, saved formats, files a fuzz target includes by `#[path]`.
- **A module added, renamed or split:** `doc/architecture/layers.toml`, then `gen_arch -- render`, and the documents that name it.
- **C** (`sdk/`, `apps/`): in the style of the file, building with GCC and clang, at both widths.
- **Goldens are not regenerated:** a picture that changes means the behaviour did.

## 5. In small steps

For each step:
1. **One** refactoring of one kind. Moving code and changing it are two steps, so that a diff can be read.
2. Build, and run the target's tests by name.
3. A failing test means the step was wrong: undo it and take a smaller one. Never change a test to fit, except for a name or path that moved.

Stop when the agreed target is done, even if the code beside it asks for more: name that in the report.

## 6. Check the whole

- `cargo test --bin warpine`, and the integration tests of what was touched, before each commit. The hooks run clippy at the commit and the full suite at the push: not beforehand as well.
- `ci/gen.sh check` when a module, a header or a table moved.
- On a hot path (VMEXIT dispatch, guest memory, drawing), compare a release build before and after (`ci/measure_smoothness.sh` for drawing).
- Read `git diff` once as a reviewer: every hunk is explained by the refactoring, and nothing else came along.

## 7. Commit, push, CI

By the `commit-and-push` skill's rules:
- one commit per topic, `refactor(scope): …`, saying what is easier to read now and that nothing else changed; tests that pin the old behaviour go before it;
- one push for the approved target, from a clean tree, once the previous push's CI is green;
- watch the Actions run to its end. A red run is fixed and pushed again before the report.

## 8. Report

- each step: the smell, the refactoring, the files;
- how it was shown that the behaviour stayed: which tests, and which were added first;
- bugs and further candidates found, not acted on;
- the commits, and CI's result.
