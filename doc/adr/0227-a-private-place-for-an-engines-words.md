# ADR-0227: A private place for what an input method engine learns

## Status

Accepted (2026-12-24)

## Context

An engine with a dictionary learns: which words its user picks, and phrases of their own.
ADR-0215 (decision 2) promises an engine a place for them, and its stage 3 left it open:
an engine's package has an empty folder in memory in the place of its data folder, gone when it ends.

Its data folder on drive C (`C:\WARPINE\DATA\<ID>`) cannot be that place. Every program outside packages reads drive C, and so does an ordinary package of the same ID, which may have a network. Learned words are a digest of what was typed.

## Decision

1. **The place is a host folder outside the drives:**
   `warpine-engine-data/<ID>` in the state directory (`$XDG_STATE_HOME`, else `~/.local/state`), beside the packages' keys and grants, open to its user alone (mode 0700).
   No process's Landlock policy names it but the engine's own namespace, so neither a program nor another package reaches it.
2. **The engine sees it as its data folder.** Its namespace mounts the place over `C:\WARPINE\DATA\<ID>`, where the empty folder was.
   So an engine keeps its words with the ordinary file calls, in its current directory, and no new call is needed.
3. **Only an engine's package gets it,** started by the launcher (ADR-0215 stage 3).
   A plain program named by a path, for whoever writes an engine, uses its own folder as before. An ordinary package of the same ID gets the folder on drive C.
4. **What is kept:** everything in the folder but `TMP`, which is in memory, so each run has its own.
   Two instances of one engine (two sessions, `--try-engine` beside a desktop) share the rest, as two programs share a folder, and settle between them who writes.
5. **No drive shows it.** A drive that would hold Warpine's state directory was refused already; now one mapped to the engines' folder, or into it, is too.
   Where drive C itself holds the state directory (`XDG_STATE_HOME` set so), the engine has the empty folder in memory, as before, and Warpine says so in its log.
6. **Nothing is learned from passwords,** as an engine is never asked about a password field, nor told of one (ADR-0215 stage 1).
7. **The user clears it** with `warpine --clear-engine-data ID`, whether or not the package is still installed; System Setup's page (ADR-0215 stage 5) will offer the same.
   The folder is moved aside, then deleted:
   an engine that is running keeps the words it holds in memory until it ends, but can write them nowhere, and the next one starts with none.

**Twelve factors:**
the engine stays a process that can be killed at any moment, and what must outlive it is in a place attached to it from outside ([processes](https://12factor.net/processes), [disposability](https://12factor.net/disposability)).
Clearing is a one-off command of the same program ([admin processes](https://12factor.net/admin-processes)).

## Alternatives not taken

- **Encrypting the words on drive C:** the key would need a private place of its own.
- **Keeping them in the input service:** it has no files at all, on purpose, and would have to understand every engine's data.
- **Private data for every package:** other packages exchange files with the user through their data folder; hiding it is a change of its own.

## Consequences

- An engine can be stopped by a crash or the end of the session while it writes: it should write a new file and then rename it.
- A package that takes an engine's ID and file name could read its words, but only as an engine, which has no way to tell anybody. Signing (ADR-0226) will hold the ID to its maker.
- A user who removes an engine keeps its words until they clear them.
- Whoever can read the user's home directory outside Warpine can read the words, as they can everything else of the user's.
- **Warpine's own (unverified):** all of it.

Tests:
an engine's package finds after a restart what it kept, on no drive and with nothing of it on drive C; the command clears it, also under a running engine; a drive mapped into the folder is refused, and with the state directory on drive C nothing is kept.
