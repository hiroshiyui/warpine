# ADR-0150: Warpine's applications on drive C:

- **Status:** Accepted (installing and the editor's help done; Workplace program objects wait for the Workplace Shell process)
- **Date:** 2026-12-03

## Context

ADR-0148 §3 left open how Warpine's own applications reach users' drives. Until now they ran from the build directory. Two things waited on it:

- **The Text Editor's help panels.** A program's help library has to sit where the help manager finds it. The editor's library sits beside its `.EXE`.
- **The module name.** A program started from a host path reported its module name as `C:\NAME.EXE` (`os2_exe_path`), even when the file lay deeper inside drive C. A program could not find files beside itself.

Real OS/2 programs find their files from their own module name: `DosQueryModuleName` of the `hmte` in the PIB, or `argv[0]`.

## Decision

1. **Where they live.** Each application gets a directory of its own, `C:\WARPINE\APPS\<NAME>\`, holding its `.EXE` and its help library (`<NAME>.HLP`), both in capitals.
2. **How they get there.**
   - `make -C apps install` copies each built application into `$(DRIVE_C)/WARPINE/APPS/<NAME>/`.
   - `DRIVE_C` defaults to Warpine's drive C, `$XDG_DATA_HOME/warpine/drive_c` (`~/.local/share/warpine/drive_c` without it).
   - Nothing is installed by `cargo build` or by Warpine at run time: applications are guest code built by GCC or clang, and the user chooses to install them.
3. **The module name of a program on a drive.**
   - When the executable Warpine starts lies inside a drive, its module name and `argv[0]` are its OS/2 path there, for example `C:\WARPINE\APPS\TEXTEDIT\TEXTEDIT.EXE`.
   - An executable outside every drive still reports `C:\NAME.EXE`.
4. **Finding their files.** An application names its own files by the directory of its module name: `DosGetInfoBlocks`, then `DosQueryModuleName`. The help manager is not changed: a full path in `HELPINIT` is read as given.
5. **The Text Editor's help.**
   - **The library.** `apps/textedit/textedit.ipf` is our own text, CC-BY-SA-4.0 like `WPHELP.HLP`, compiled by the pinned `wipfc` into `textedit.hlp`. The compiled file is committed, so a build needs no Open Watcom. A test checks it matches its source.
   - **The help instance.** The editor creates one for `TEXTEDIT.HLP` beside itself, with a help table, so F1 shows the general panel.
   - **The Help menu.** General help, Keys help, Help index, About.
   - **Without the library** (run from the build directory), the Help items say help is not installed.
6. **Not yet.** The Workplace program objects for the applications, and the Desktop folder they would show in, wait for the Workplace Shell process (ADR-0130's `Win*Object` calls served by it), as `doc/TODOs.md` records.

## Consequences

- An installed Text Editor has help panels, and F1 works.
- Every program started from a drive now sees its real path. Programs that compared their module name with `C:\NAME.EXE` see the longer path; no Warpine test did.
- Installing is a manual step until application bundles exist (`doc/TODOs.md`: self-contained application bundles).
- **Warpine's own (unverified):** the `C:\WARPINE\APPS\<NAME>` layout; installing by `make`; the help panels' text and numbers.
