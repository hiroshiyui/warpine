# 0252. Files outlive a version

- **Status:** Accepted (by the maintainer's word to go on by the plan, 2027-01-01)
- **Date:** 2027-01-01

## Context

Programs have a promise for 1.0 (ADR-0243).
The files a user has do not: no document says which of them a later Warpine reads, nor what an older Warpine does with one that a later version wrote.

A look at every file Warpine keeps showed two defects.

- Most formats carry a version, but not every reader tells a **later** version from a **damaged** file.
  A package's grants and the words an input method had learned were read as empty when a later version had written them, and the next change wrote an empty file's worth over them: trying an older Warpine for a minute lost them.
- No test read a file that an older release had really written. The unit tests write what they read.

## Decision

### 1. Every kept format has a version, and Warpine reads all up to its own

| File | Where its version is | Now |
|---|---|---|
| A WE program or DLL | its extension header | 2 (1 is read) |
| A package (`.WAP`) | `format` in `WAP.TOML` | 6 (1 to 5 are read) |
| An old package signature (`WAP.SIG`) | `WAPSIG1` | 1 |
| A message file (`.MSG`) | its header | 1 |
| A metafile (`.MET`) | its header | 1 |
| The settings, `settings.toml` | `format` | 1 |
| A profile, `OS2.INI` among them | its first line | 1 |
| A package's recorded key | its first line | 2 (the first form, without a version, is read) |
| A package's grants | its first line | 1 |
| What an input method learned, `LEARNED.DAT` | its fourth byte | 1 |

| The Workplace Shell's state of a file or folder, the attribute `WARPINE.WPSTATE` | its second word | 1 |

A file's first line is its format's name, a space and the version in decimal digits, and stays so in every later version; `LEARNED.DAT` keeps its four bytes, `settings.toml` its line `format = "N"` under `[settings]`.
An older Warpine knows a later file by these alone.

LX programs, OpenPGP signatures and OS/2's own extended attributes have the formats of others, whose versions are not Warpine's.
A few small records have no version: which package may start which (`.allowed-starts`), service files (`.SVC`), and the files that hold attributes where the host's file system cannot.
What a program does not know in them it leaves as it is; a change that it would misread needs a new name.
What lies in the runtime folder (the session's tables and sockets) is not kept: it always comes from one build.

### 2. A later version is refused by name, and never written over

- The message says which file, and that it needs a newer Warpine.
- The file stays as it is, byte for byte. Only the user removes it: `--forget-package-key` and System Setup's *Clear* still do.
- The desktop's archives are copies that replace one another: the oldest goes, whatever its version. One whose profiles this Warpine cannot open is not put back.
- A damaged file is treated as before: each format's own rule holds.

What is refused is the smallest thing that would go wrong:

| File | What does not happen |
|---|---|
| A program, a package, a message file, a metafile | it is not loaded |
| A package's key or grants | the package does not start |
| The user's or the system's profile on drive C | no program starts: none could read its settings and objects, or keep any |
| Another profile | `PMERR_INI_FILE_CORRUPT`, as for a file that is none: OS/2 has no error for it |
| The settings | no change is made and no program starts: its drives, and what it denies to packages, would be lost without a word |
| What an input method learned | it starts with nothing learned and keeps nothing; told in the log alone, since typing goes on |
| The state of a file or folder in the Workplace Shell | it has the usual look and settings, and changes to them last until it is closed |

### 3. When a version grows

- Only when an older Warpine would misread the file, or lose what it does not know. What an older reader leaves alone needs no new version.
- The profile's version covers the values Warpine itself keeps in it: the desktop's objects, windows' places, the input methods' order.
  One of them that older versions would misread raises the profile's.
- A version is raised by the first write that needs it, not by reading.
- A new setting needs none. An older Warpine leaves out the table or key it does not know when a program starts, with a warning, and keeps the rest; `warpine --settings` changes nothing in such a file.

### 4. Since v0.7.0, and through 1.x

Every 1.x reads what v0.7.0, the release before the plan for 1.0, and every later one wrote.
What a program keeps in its own files is its own affair.

### 5. Real old data is tested

`tools/old_data.sh TAG` builds a release from its tag and uses it as a user would:
programs with their profiles, desktop objects, attributes and metafiles, a signed package with its trust and grants, the settings, words learned by the input methods, and the Workplace Shell's desktop.
What is then on the disk is in `tests/old_data/TAG.tar.gz`, never made again.
The integration tests open it with today's Warpine, its Shell and its engines.
Each release that changes a format adds its own.

By the twelve factors (https://12factor.net/): what is kept is apart from the release that runs (factor V), and a release that cannot use it says so at once and ends (factor IX).

## Considered

- **Reading what can be read of a later version:** it loses silently what it does not know. That is the defect this record ends.
- **A backup before writing over:** the user would have to know of it, and which of the two is right.
- **Only programs that use the profile refused:** nearly all do, through PM's colours and fonts. One that starts and then can keep nothing is worse than one that says why it does not start.
- **Keeping the old programs of the Shell and the applications with the data:** they are replaced with Warpine itself (`make -C apps install`), and some of their calls are private (ADR-0243).

## Consequences

- An older Warpine may be tried on the same folders: at worst it refuses.
- 0.8.0 and older do not know rule 2. For them it holds only where they already did it.
- A program that may write to `C:\OS2` can keep every other from starting by writing a later version into `OS2.INI`. It could delete drive C as well; the message names the file.
- The rules are Warpine's own choices; OS/2 has nothing to compare (`doc/unverified.md`).
