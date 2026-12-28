# ADR-0211: Application permissions, after Flatpak's model

- **Status:** Accepted (2026-12-18)
- **Date:** 2026-12-18
- **Relates to:**
  ADR-0165 (`.WAP` packages; its `[permissions]` grow here), ADR-0166 / 0167 (the message bus and its policy), ADR-0169 (namespaces for packages), ADR-0111 (Landlock), ADR-0124 (seccomp), ADR-0170 (the Shell as a bus service for packages), ADR-0171 (the host's session bus), ADR-0204 (host settings and System Setup)

## Context

A package's manifest names what it may reach (ADR-0165 step 6):
`read` and `write` folders, `network = "none" | "client" | "server"`, `devices` (`sound` enforced; `serial` and `printer` reserved), and since format `"2"` a `[bus]` policy.
Each was added when a step needed it.
Nothing states what a package gets with *no* grant, the user cannot see or change a package's grants, and a package that only wants one file the user picks must still ask for a folder.

[Flatpak's sandbox permissions](https://docs.flatpak.org/en/latest/sandbox-permissions.html) are a worked model of the same problem on the same kernel features:
a default sandbox, a small vocabulary of grants by kind, the advice to prefer portals to broad grants, user overrides, and a list of grants to treat as dangerous.
This record adopts its structure. It is a design reference only: no code or text is taken, and every name below is Warpine's own (unverified).

## Decision

### 1. The default sandbox

With no `[permissions]` and no `[bus]`, a package's processes get exactly this, and the reference manual says so in one place:

| Kind | Default |
|---|---|
| Files | its own `.WAP`, read-only, at `C:\WARPINE\PACKAGES\<ID>`; its data folder `C:\WARPINE\DATA\<ID>` with `TMP`, read-write; Warpine's own `C:\OS2` read-only |
| Network | none (an empty network namespace) |
| Devices | Warpine's own few (`PACKAGE_DEVICES`); no sound |
| Bus | its ID and sub-names to own; Warpine's services to talk to |
| Windows | its own; no other program's (ADR-0169 addendum) |
| Profile | its own user profile in its data folder |

One test holds the whole set (a package with an empty manifest probing each row), so a later change to a default is seen.

### 2. A new manifest format, `"4"`

The vocabulary below is format `"4"`'s `[permissions]`. Formats `"1"` to `"3"` keep their keys and meanings; a format-4 manifest is refused by an older Warpine as needing a newer one, as today.

**Files.** `files = [...]`, each entry a place with an optional access suffix:

- a named folder: `desktop`, `documents`, `downloads`, `music`, `pictures`, `videos`, each a folder of drive C (the Desktop is `C:\Desktop`; the others are made under `C:\` at first use), optionally with a sub-path (`documents/Notes`);
- an OS/2 path (`D:\DATA`), or a whole drive (`D:`), the broadest grant there is;
- suffix `:ro` (read-only), `:rw` (read-write, the default for a named folder's sub-path the package made) or `:create` (read-write, and made if missing).

`read` / `write` of the older formats stay readable in format 4 as `path:ro` / `path:rw`.
Never grantable, whatever the manifest says (refused at `wap build` and at the start):
`C:\OS2`, `C:\WARPINE` but the package's own data folder, other packages' data folders.

**Network.** `network = "none" | "loopback" | "client" | "server"`. `loopback` is new: sockets to and from 127.0.0.1 and `::1` only.
Flatpak warns that sharing the network exposes abstract Unix sockets; here a package's network namespace and the services directory outside its Landlock scope already keep those from it (ADR-0167 amendment), and that stays the rule for every level.

**Devices.** `devices = [...]`:
`sound`, `printer`, `serial` as today; `gpu`, `input` (game controllers) and `usb:<query>` (by vendor and product, or by class) each when Warpine reaches that device class, with `nousb:<query>` denials winning.
There is no "all devices" grant.

**Bus.** `[bus]` as in format 2. The default (own the package's ID and sub-names, talk to Warpine's services) needs no table.
Whole-bus access is `talk = ["*"]` and is a dangerous grant (below). The host's session bus stays out of every guest's reach (ADR-0171).

### 3. Portals before grants

Most packages should need no broad grant. Warpine's services act for the package, with the user choosing:

- **Files:**
  the standard file dialog (`WinFileDlg`) of a package's process is shown by the Shell (or the desktop server), outside the package, and the file or folder the user picks is granted to it for that run, or kept (below).
  The Shell's "Open with" already does this for opening a granted file with another program.
- **Opening:** a URI or file opened with its associated program (`org.warpine.Shell`).
- **Notifications, printing:** as they exist.
- **Later:** screenshots, keeping the session from ending.

### 4. A permission store, and the user's overrides

- **The store.** What the user granted through a portal, kept per package ID with the key it was signed with, beside the package keys in `$XDG_STATE_HOME`, outside every guest's reach.
- **Overrides.**
  The user narrows or widens a package's grants; kept with the host's settings (ADR-0204), written only by `warpine --settings` and System Setup's page through it, never by a guest.
  A denial wins over the manifest, and over a portal grant.
- **System Setup** lists each package's manifest grants, its stored portal grants and its overrides, and takes any of the last two back.

### 5. Dangerous grants are shown

`wap verify`, a package's first start and System Setup name these before the package runs:
a whole drive writable, `network = "server"`, `talk = ["*"]`, any `usb:` grant by class.
The first start asks once, on the desktop; the answer is kept in the store.

### 6. Programs outside packages

The same vocabulary, from a manifest beside the program (`NAME.PERMISSIONS`, the `[permissions]` and `[bus]` tables alone), with one more key, `execute-protection = false`, for a program that needs it off (ADR-0131).
A program without one runs as today: the user's drives, no narrowing. Landlock and seccomp are narrowed per process from the manifest as they are for a package.

### 7. Left out

Conditional grants (Flatpak 1.17's `--socket-if` / `--device-if`) are not designed until a real package needs one.

## Steps

1. The default sandbox written in the reference manual, with its one test (no code change expected; a difference found is a bug).
2. Format `"4"`: `files` with named folders and suffixes, the never-grantable list at `wap build`; `network = "loopback"`.
3. The file-dialog portal for packages, and the permission store.
4. Overrides in the host settings and System Setup's page.
5. Dangerous grants named by `wap verify`, the first start and System Setup.
6. `NAME.PERMISSIONS` for programs outside packages.
7. Devices beyond `sound`, each with its device class.

## Consequences

- A package's reach is stated, visible and changeable by the user, and most packages can ask for nothing.
- The manifest gains a fourth format and a second way to say a file grant; the older formats stay.
- The file dialog for a package runs in another process:
  its answer crosses the bus, and the grant must reach a process that is already confined (Landlock rules cannot be widened:
  the file is handed over as a descriptor, or mounted into the package's namespace by its anchor). Step 3 decides which, in an addendum.
- Every name here is Warpine's own: unverified (`doc/unverified.md`).

## Addendum (2026-12-18): step 1 built

The default sandbox is stated in the reference manual (*Application Packages: the Default Sandbox*) and held by one test:
`samples/wap_hello`, packed with a manifest that grants nothing and started with `default`, probes the files, network and profile rows (`wap_packages_built_by_gcc_and_clang_verify`).
No difference from the table was found, so no code changed. The bus, windows and devices rows stay with their own tests (`doc/TODOs.md`).
The decision's other steps still wait for this record to be accepted.

## Addendum (2026-12-18): accepted; step 2 built

The user accepted this record with the plan for steps 2 to 6. Step 2, format `"4"`, is built (`src/wap/manifest.rs`), with these choices of detail, all Warpine's own (unverified):

- **A `files` entry without a suffix is `:ro`**, the least a grant can mean. The decision's wording for `:rw` ("the default for a named folder's sub-path the package made") is dropped: every entry says what it wants.
- **Named folders are fixed folders of drive C:** `C:\Desktop`, `C:\Documents`, `C:\Downloads`, `C:\Music`, `C:\Pictures`, `C:\Videos`.
  A sub-path is written with `/` (`documents/Notes`).
  A named folder that does not exist is granted only with `:create`, which makes it before the package starts; `:create` on a whole drive is refused.
- **Entries join the older lists:**
  the parser turns each into an OS/2 path in `read` or `write`, so everything after it (Landlock rules, namespaces, the bus's grants, the Shell's checks) is as before.
  `read` / `write` stay valid keys in format 4.
- **Never granted:** `C:\WARPINE` was refused in every format already; format 4 also refuses `C:\OS2` and what is in it.
  Formats 1 to 3 keep accepting a `C:\OS2` grant, which the VFS keeps from the guest as before. Another package's data folder is inside `C:\WARPINE`.
- **`network = "loopback"`** is the package's own network namespace with its loopback interface brought up by the process that makes the namespace, and a seccomp filter that allows only `AF_UNIX`, `AF_INET` and `AF_INET6` sockets.
  Where a package runs without namespaces (`WARPINE_NAMESPACES=off`), loopback narrows to no network: nothing else can hold the addresses.

`wap new` still writes a format-1 manifest; `wap verify` prints a format-4 manifest's grants in its reads, writes and makes lines.
Tested by `format_4_grants_files_by_name_and_access` and `wap_hello format4` (`samples/wap_hello/pkg4/WAP.TOML`).

## Addendum (2026-12-18): step 3 built, the file portal and the permission store

Built in `src/permission_store.rs`, `src/loader/portal.rs`, `pm_filedlg.rs`, `pmwp_objects.rs` and the Shell's `ChooseFile`. Every choice here is Warpine's own (unverified).

**Who opens the file.** The plan said the Shell opens the picked file and passes its descriptor. Built otherwise, for two reasons:
the bus carries no descriptors with a call's reply, and one descriptor passed once would give every `DosOpen` of the file the same file position. So:

- **The Shell records, it does not open.**
  Its `ChooseFile` (`org.warpine.Shell`) shows the standard file dialog for the calling package, with a check box "Keep for this program's next runs" (`WRP_FDS_KEEPBOX`, `WRP_DID_KEEP_CB`), and records the picked file with `WrpGrantFile` (WARPINE.46), which only the installed Shell may call.
- **The package's first process opens.**
  The `warpine X.WAP` process that stays outside the package's namespaces (its anchor) keeps a socket pair to the process inside (`WARPINE_PORTAL_FD`).
  When the package's `DosOpen` is refused by its own grants, it asks the anchor, which opens the file through its own drives only if the store grants it to this package, as granted (read, or write too), and sends the descriptor (`SCM_RIGHTS`).
  Each open is a file of its own.
- **A kept grant** is added to the manifest's read or write list at the package's next start, so it is in its Landlock rules and namespaces like a manifest grant, and needs no portal.

**The store.**
One text file per package ID in `$XDG_STATE_HOME/warpine-package-grants` (mode 0700, files 0600; `warpine-grants 1`, a `signer` line, then `keep|once rw|ro <path>` lines; at most 256 grants, 128 KiB read).
A package's process never reaches the directory: its Landlock rules leave it out, and the kept grants come to it from its anchor.
A store whose signer differs from the package's is emptied at the start; grants of one run (`once`) are dropped when the package starts with no other run of it going.
The reader is fuzzed as `permission_store`.

**What a portal grant is.** One file, never a folder:
`ChooseFile` grants what the dialog names, to write too (a Save As dialog's file is made by the package's open).
Files of `C:\OS2` and `C:\WARPINE` are never granted, by the Shell's call and by the anchor alike.

**Limits, left open in `doc/TODOs.md`:**

- Only the package's first process has the portal: a program it starts shows its own dialog over the package's grants. Without namespaces (`WARPINE_NAMESPACES=off`) there is no anchor, so no portal.
- Only opening goes through the portal: `DosQueryPathInfo`, `DosDelete`, `DosMove` and `DosFindFirst` of a granted file outside the package's grants fail as before, until the next start for a kept one.
- The plain modal dialog only: one with the program's own template or procedure, a modeless one, or one for several files is drawn in the package's process over its own grants.
- The package's thread waits for the Shell's answer (at most 15 minutes) without dispatching messages; one dialog at a time for all packages.
- The portal's dialog is not yet checked on a real desktop (`ci/check_desktop.sh`).

Tested by the store's and the portal's unit tests, `only_the_shell_records_a_grant`, and `wps_shell_test busfile` / `busfilekept` in `workplace_shell_process_carries_out_object_calls` (32-bit and WE Shells):
a scripted Shell dialog, the file read and written through the portal, then opened in a later run as a kept grant.

## Addendum (2026-12-18): step 4 built, the user's overrides

Built in `src/settings/file.rs` (pure, fuzzed with `host_settings`), `src/settings/mod.rs` and one line of a package's start in `main.rs`. All Warpine's own (unverified).

- **Where they are kept.**
  The host settings file gets one table per package, `[package-N]` (numbered from 1, as a table name holds no dot) with `id`, `deny` and `allow`.
  Written only by `warpine --settings deny-grant ID GRANT`, `allow-grant ID GRANT` and `forget-grant ID GRANT`.
- **A grant word** is `sound`, `network:loopback|client|server`, or a place as a manifest's `files` names one (`documents`, `D:\DATA`, `D:`) with `:ro` or `:rw`. A bare `network` is a word of `deny` alone.
- **Allowing** adds: a place to read (or with `:rw` to write), `sound`, the network at least at that level.
- **Denying** takes away, and wins over the manifest, over a file kept through the portal and over `allow`:
  - `network:LEVEL` leaves the level just below it; a bare `network` leaves none.
  - A place is denied wholly, or with `:rw` only its writing.
  - Landlock has no rule that takes a folder out of a granted one. So a denied place also drops a grant that **holds** it: denying `C:\Documents\Private` to a package granted `documents` leaves it without `documents`.
- **One place applies them:** where a package's permissions are settled at its start, after the kept portal grants.
  The process inside the namespaces gets the overrides from its first process with the drives' settings, and applies the same function.
- **The portal** refuses a denied file too: the Shell's `WrpGrantFile` does not record it, and the package's first process does not open it.
- **`forget-grant`** takes a word out of both lists and, when it names a file, out of the package's permission store (a file granted through the portal).
- **System Setup's Packages page** lists them under the manifest's grants ("Changed by the user":
  `deny` / `allow` lines, then the portal's `keep` / `once` files), read through `WrpQueryPackageGrants` (WARPINE.47), which a package's process may not call.
  The page changes nothing: no guest writes the host's settings, so it names the command.
  This narrows the decision's "takes any of the last two back" to the command line.

Overrides take effect at a package's next start.
Tested by `overrides_narrow_and_widen_a_packages_grants`, `a_package_s_grants_are_denied_allowed_and_forgotten`, `wap_hello overrides` (a denied named folder, a denied network, an allowed folder) and System Setup's `/LIST` after the three commands.

## Addendum (2026-12-18): step 5 built, dangerous grants

Built in `src/wap/manifest.rs` (`dangerous`), `src/bin/wap.rs`, `main.rs` (`confirm_dangerous`, `allow_grants`), the permission store and the Shell's `ConfirmGrants`. All Warpine's own (unverified).

- **What is dangerous:** a whole drive to write (`write D:`) and serving the network (`network server`). Whole-bus access cannot be written in a manifest (a `talk` entry needs a name of two parts), and USB devices wait for step 7.
- **`wap verify`** prints a `dangerous:` line for each, saying what the package may do with it.
- **The first start.**
  A package's first process, before it makes its namespaces, takes the dangerous grants of the manifest that the user's overrides left, and asks about those the permission store does not hold as allowed (`allowed NAME` lines, per package and signer; a new signer empties them):
  - **With the Workplace Shell:**
    it calls the Shell's `ConfirmGrants` on a bus link of its own, outside every package; the Shell shows a system-modal message box naming the package and what it wants, No being the default.
    Yes is kept in the store; No refuses this start and keeps nothing, so the next start asks again.
  - **Headless (`WARPINE_HEADLESS`), or with no Shell answering:** the package is refused, and the message names `warpine --allow-grants ID`. This is the user's choice of 2026-12-18.
- **`warpine --allow-grants ID|FILE.WAP`** records the answer: for a package file, or for the ID of a package in `C:\WARPINE\APPS`.
- **Not asked again:** the process inside the namespaces, and a program the package itself starts, run under what was settled. A grant the user added by an override (`allow-grant ID D::rw`) is not asked about: the user wrote it.
- **System Setup's Packages page** marks them (`! Dangerous: network server (allowed)`), from `WrpQueryPackageGrants`, which now takes the package's file.
- **The broker remembers a call for 15 minutes** (`proto::MAX_USER_WAIT`), not 70 seconds: the question and the file dialog wait for a person. A program's own `WrpBusCall` still waits 60 seconds at most.

Left open (`doc/TODOs.md`): no command takes an answer back (the store's file is deleted by hand; `--forget-grants` since round ten, below); the question is not yet checked on a real desktop.

Tested by `dangerous_grants_are_named`, the store's tests, and in `workplace_shell_process_carries_out_object_calls` (32-bit and WE Shells):
refused headless with the command's name, asked through a scripted Shell and started, not asked at the next start, and allowed by `--allow-grants`.
System Setup's `/LIST` marks a package that asks for both.

## Addendum (2026-12-18): step 6 built, a program's permissions file

Built in `src/wap/manifest.rs` (`parse_program_permissions`), `main.rs` (`program_permissions`, `confine_program`), `src/sandbox.rs` (`Program::Confined`) and `wap verify`. All Warpine's own (unverified).

- **The file.** `PROG.PERMISSIONS` (or `prog.permissions`) beside `PROG.EXE` on the host, read by Warpine before the program starts:
  a `[permissions]` table as format `"4"`'s (`files`, `read`, `write`, `network`, `devices`) and `execute-protection = false | true` in it.
  `wap verify PROG.PERMISSIONS` checks and shows one.
- **No `[bus]` table**, against decision 6's text: a program outside packages has no ID, so no name to own and no policy the broker could hold it to. A program with the file gets no bus at all; the table is refused, with that reason.
- **What it does.** The program's process is confined as a package's is:
  Landlock holds its grants in place of the drives (with Warpine's `C:\OS2` and `CONFIG.SYS`, the program's own directory to read), `C:\OS2` and `C:\WARPINE` are kept from the guest, the packages' keys and grants are read-only,
  the Workplace Shell's pipe and the bus are closed, other programs' windows are out of reach, sound is refused without `devices = ["sound"]`, and the network is narrowed by the seccomp filter.
  What it starts inherits all of it.
- **What it keeps, unlike a package:** the user's profile (it has no data folder to hold one of its own), its current directory, and no package folder.
- **No namespaces**, against this plan's first sketch (namespaces when the grants narrow the network):
  a package's namespaces are made by an anchor process that passes on its OS/2 process and registers with the broker, none of which a plain program has.
  So `network = "loopback"` narrows to no network, as for a package run without namespaces, and a program with the file can still `connect` to a Unix socket it can name (the item in `doc/TODOs.md` for packages without namespaces).
- **`execute-protection = false`** runs a 32-bit program without no-execute memory (ADR-0131), as `WARPINE_NX=off` does for every program. A WE program always has it.
- **A file that does not parse** stops the program from starting: running it unconfined would undo what the file was written for.
- **A program without the file runs as before.** The file narrows; it is the user's, not the program's:
  a program that could write beside itself could change it for its next start, so it only holds where the program's directory is outside its write grants (the directory itself is granted read-only).

Tested by `a_programs_permissions_file_is_its_permissions_table_alone`, the sandbox policy's test, `wap_hello program` in `wap_packages_built_by_gcc_and_clang_verify` (the grant, the drive outside it, `C:\OS2`, no socket, the profile; a bad file refused; no file reaching the drive) and `test_no_execute_memory` (`execute-protection` both ways).
The manifest's fuzz target reads permissions files too.

## Addendum (2026-12-18): code review of steps 2 to 6

An independent read of the five commits found these, fixed together:

- **A whole drive written `D:\`** was granted whole but not named dangerous (`dangerous` compared the length with 2). `manifest::is_whole_drive` now decides it everywhere.
- **`C:\CONFIG.SYS` could be granted** to write (format `"4"`'s never-granted list held `C:\OS2` alone; the portal used the same check), and a whole drive C to write held it too.
  Its `RUN=` lines are started by the session's services manager outside every package.
  It is refused as a grant, and kept from every confined guest in the drives whatever was granted (`inherit::protect_from_guest`).
- **The dangerous-grants question was skipped for a start by the same package ID**, on the thought that such a process runs under what was settled.
  One the package starter runs afresh gets the new file's manifest: a package could pack a file of its own ID with wider grants and start it unasked.
  Only a process that stays in its starter's sandbox (`namespace::started_confined`) is passed over now.
- **A program with a permissions file could start a package** through the package starter, which ran it with the package's own grants. Such a program starts no package.
- **A permissions file within its program's write grants** could be rewritten for the next start: a write grant that reaches the program's folder refuses the start. The file is found by any spelling of its name (`Prog.Permissions`).
- **The portal's answers carry no request number**: a request unanswered in 5 s ends the portal for that process, so a late answer is never read as the next request's.
- **The Shell's file dialog** names the package first in its title (a long title pushed it out), and the question about grants refuses a list too long to show whole in place of cutting it.
- **The store's directory and run lock** are made for the user alone (0700, 0600).
- **System Setup** says when a package's list does not fit, in place of showing nothing.
- **The broker** keeps the 15 minutes for calls that wait for the user (a program outside packages, a package's `ChooseFile`); a package's other calls are forgotten after 70 s again.

Left open (`doc/TODOs.md`):
the portal's round trip runs under the drive manager's lock (against ADR-0168's rule; 5 s at worst, once; closed by the addendum of 2026-12-23); no test starts a same-ID package with wider grants through the starter.

One consequence showed at the push:
the Text Editor's package (`apps/textedit/WAP.TOML`) asks for `write = ["C:\\"]`, so it is now asked about at its first start, and refused headless until `warpine --allow-grants org.warpine.textedit`.
Its manifest is left as it is:
narrowing it to named folders with the file portal would stop it opening a file anywhere on drive C by its name (a `.TXT` opened from a folder), so the user decided to keep it (2026-12-18) until the Shell grants a file opened from a folder as it does one picked in the dialog (`doc/TODOs.md`).

## Addendum (2026-12-19): answers taken back (round ten K1)

- **`warpine --forget-grants ID|FILE.WAP`** takes back the dangerous grants the user allowed a package (its store's `allowed` lines; `Store::forget_allowed`).
  The package's next start asks again. An ID need not be installed, as the answers are kept by ID. The portal's file grants stay.
- **The "No" answer is tested:** a scripted Shell answers No (the box's default, Enter); the package does not start, and nothing is kept.
- **A package's own ID with wider grants.**
  One of its programs started in its sandbox, inside its namespaces, inherits that sandbox's rules and cannot widen them, so it is not asked about.
  One the package starter runs afresh (a package run without namespaces, where the kernel refuses them) is asked as any first start.
  The decision is `main.rs`'s `asks_about_dangerous`, unit-tested. The starter's path cannot be reached by an integration test here:
  it needs a host that refuses namespaces to one process and not to the starter.

Tested by `allowed_grants_are_taken_back`, `dangerous_grants_are_asked_where_a_manifest_takes_effect` and `workplace_shell_process_carries_out_object_calls` (forget by ID, refused headless, asked, No refuses and keeps nothing).

## Addendum 2026-12-23: the portal asked without the drive manager's lock (round forty-eight)

`vfs::open_file` lets the drive manager's lock go between the drives' refusal and the portal's answer, as ADR-0168 wants for I/O; the process's other threads use their files meanwhile.
It keeps the drive's backend and the path as the program's open resolved them.
When the answer comes, the drive must still have that backend (`ERROR_INVALID_DRIVE`), and the process a handle left (`ERROR_TOO_MANY_OPEN_FILES`); a file already created by the portal's open then stays.
A file the portal refuses fails with the drive's own error.
`DosOpen`, REXX's streams, recordings, sound files and metafiles open through it; A handle Warpine opens for itself is used or closed under the lock that made it (`open_file_then`, `open_host_file`), so another thread cannot close it and get its number in between.
`DriveManager::open_file`, for files Warpine names itself (Help's `C:\HELP.TXT`, the spooler's `C:\SPOOL`), asks no portal any more:
a package that may not write there prints no help text, even where the user granted it that very file. Tests:
`a_portal_is_asked_without_the_drive_managers_lock`, `a_portals_file_joins_only_the_drive_it_was_asked_for` (`vfs.rs`).
