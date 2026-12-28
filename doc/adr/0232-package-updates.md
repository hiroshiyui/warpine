# ADR-0232: A newer package replaces the installed one

## Status

Accepted (2026-12-26)

## Context

A package is installed by copying its `.WAP` file into `C:\WARPINE\APPS` (ADR-0165).
Its data folder, the user's grants (ADR-0211) and the key it is held to (ADR-0226) are kept by its ID, outside the file.
So a newer version finds them, but nothing helped the user to get there:
a newer file opened from a download folder ran beside the installed one, over the same data; dropped into `APPS` under another name it was a second package of the same ID, and which of the two counted went by the file's name.
An older version ran over data a newer one had written.

## Decision

1. **Opening a newer version offers to replace the installed one.**
   When the user starts a package file outside `C:\WARPINE\APPS` whose ID is installed there with a lower version, Warpine asks: replace it, or do not run it.
   There is no "run without replacing", as the newer program would change the data the older one has to read afterwards.
   The user is asked where a package's signer is asked about (ADR-0226): at the terminal, else in a box of the Workplace Shell.
   Where nobody can be asked, or a package or confined program started it, it does not start, and the message names the command.
2. **`warpine --update-package FILE.WAP`** does the same without a question and without starting it.
   It is how an input method engine is updated, as nobody starts one by opening it. A package that is not installed is refused: this is no installer.
   New dangerous grants are not asked about here, but at the next start, as always.
3. **Versions** are compared number by number, a missing one being 0 (`1.2` is `1.2.0`, and older than `1.10`).
   - **An older one does not start** while a newer one is installed. Who wants it back deletes the installed file first.
   - **The same version** runs as it did, without a question, if its key passes item 4: a publisher tries out builds that way.
4. **The key must be the installed package's.** The rule is ADR-0226's for an ID, and it is held against the installed file's own signature too:
   a package installed and never started has no recorded key yet.
   An unsigned package may be replaced by an unsigned or a signed one, a signed one never by an unsigned one.
5. **Everything else is asked first.** The file is replaced last, when nothing refuses the new version any more:
   signer, new dangerous grants, then the old file's place.
   Grants already allowed stay, and only new dangerous ones are asked about, as the permission store does it already; an unsigned package that becomes a signed one is asked about afresh, as those grants were not given to its signer.
   As the user may take long to answer, key and versions are judged once more when the file is replaced, and before a package runs.
6. **Not while it runs.** Every run of a package holds a shared lock (`.ID.run`); the update takes it alone, or refuses and says so.
   A running package would else start its other programs from the new file.
   An input method engine starts none and is all in memory, and runs as long as somebody types: it holds no lock, and its new version works from its next start.
   Its launcher chooses the file, and `--try-engine FILE` tries any version.
7. **How:** the new file is written beside the old one, flushed to the disk, and renamed over it.
   So the installed file is the old one or the new one, never a part, and it keeps its name:
   program objects, associations and the host's menu entries go on naming it.
8. **Two files of one ID in `APPS`:**
   the higher version counts, for Warpine (its session services, bus names and menu entries too) and for the Workplace Shell and System Setup.
   It counts by what its manifest says, even when its key or signature is refused: falling back to the older one would hide that something is wrong.
   The refusal names the file.

Updates come from files only; Warpine looks for none on the network (the maintainer, 2026-12-25).

**Twelve factors:**
the program and its data are apart, so one is exchanged without the other ([backing services](https://12factor.net/backing-services)); an update is one step from one release to the next ([build, release, run](https://12factor.net/build-release-run)).

**Warpine's own (unverified):** all of it; OS/2 has no packages.

## Alternatives not taken

- **Replacing without a question when the key is trusted:** opening a file to look at it would change what is installed.
- **Keeping the old file for a way back:** the data may be the new version's already, so an old program would not be a way back.
- **Ending the running program for the user:** it may hold unsaved work.

## Consequences

- A newer version on a host without a running Shell, opened without a terminal, does not start any more; it did, over the installed one's data.
- The version is the publisher's word. It keeps nobody from publishing an old fault under a new number; the signature says whose number it is.
- The Shell's program object shows a new title or icon at its next start.
