# ADR-0009: Map OS/2 drives to host directories, with C: in the user's data directory

- **Status:** Accepted
- **Date:** 2026-03-14
- **Sources:** commit df92bba ("define VFS trait architecture …"); `src/loader/vfs.rs`, `vfs_hostdir.rs`; developer guide (VFS); commit 802e7af (tests off drive C)

## Context

OS/2 programs expect drive letters, case-insensitive HPFS names, extended attributes and OS/2 sharing and locking semantics. Warpine runs on a Linux file system.

## Decision

A `VfsBackend` trait carries the OS/2 file-system semantics; `DriveManager` maps drive letters to backends.
`HostDirBackend` serves a host directory as an HPFS-like drive:
case-insensitive, case-preserving lookup, long names, sharing modes, sandboxing to its root, extended attributes in xattrs or a sidecar, `fcntl` locks.

- Drive C: is `$XDG_DATA_HOME/warpine/drive_c` (by default `~/.local/share/warpine/drive_c`), created on first use.
- Tests never use the user's drive C: integration tests run Warpine with a temporary `XDG_DATA_HOME`, and unit tests mount `target/test-drive-c`.

## Consequences

- OS/2 paths never reach the host unchecked; `..` cannot leave a drive.
- The user's OS/2 files persist between runs in one place.
- Other backends (archives, network) can be added behind the same trait.

## Addendum (2026-12-08): used beneath the root

**Context.** The backend checks a host path (canonicalized, compared with the root) and then uses it by name.
Between the two, the host user, or a program on the host, can replace a folder on the path with a symbolic link out of the drive, and the use follows it (code review 2026-12-03).

**Decision.** `HostDirBackend` holds the drive's root open (`vfs_beneath::RootDir`, `O_PATH | O_DIRECTORY`).
Opening a file, listing a folder, copying, renaming, deleting and making a folder walk the checked path again from that descriptor with `openat2(RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS)`:
the kernel refuses a walk that would leave the drive (`EXDEV`, an absolute link, `..` past the root) and Warpine reports it as `ERROR_ACCESS_DENIED`.
A delete, rename or new folder acts on its last name through its parent's descriptor (`unlinkat`, `renameat`, `mkdirat`), so a link is deleted or renamed, never its target.
Links that stay inside the drive keep working (relative ones; an absolute link into the drive is refused now).
Without `openat2` (Linux before 5.6, `ENOSYS`) each name is opened with `O_NOFOLLOW` in turn, following no link at all.

**Consequences.**
The race is closed for the calls that open, change or list; reading a path's status, attributes and EAs still went by the checked path (done since:
the amendment below). No new system call is denied to the guest's seccomp role (`openat2`, `unlinkat`, `renameat`, `mkdirat` are not on its list). Tests:
`vfs_beneath.rs` (operations beneath the root, a folder swapped for a link out of the drive refused for each operation, the kernel refusing the walk itself).

## Addendum (2026-12-08, code review): statuses, helper files and the checks beneath the root

What the first addendum left to follow is done.

**Decision.**
- **A file's status** (metadata, permissions, times, extended attributes) is read and changed through a descriptor opened beneath the root with `O_PATH` (`RootDir::node`):
  a link inside the drive is followed, one that leaves it is refused, and so is a link at the last name.
  Calls that need a path (`chmod`, `utimensat`, the `*xattr` calls) go to `/proc/self/fd/<n>` (`proc_path`), which names that file and no other.
  `DosSetFileInfo` uses the open file's descriptor.
- **The helper files** (the EA and attribute sidecars, `.os2ea`, and `.vol_label`) are read and written beneath the root with `O_NOFOLLOW | O_NONBLOCK` (`read_small`, `write_small`, `ensure_dir`):
  each a regular file, never reached through a link at its last name, and capped (1 byte of attributes, 64 KB of EAs, 255 bytes of label).
  An EA sidecar that cannot be read is an error, no longer "no EAs"; a value over 65,535 bytes is `ERROR_EA_LIST_INCONSISTENT`. A drive's root keeps no sidecar.
- **The checks walk beneath the root too.**
  `sandboxed_path` reads the real path back from `/proc/self/fd` after a walk (`RootDir::canonical`) instead of `canonicalize`; the case-insensitive lookup lists and tests names beneath the root (`RootDir::names`, which returns `OsString`, and `exists`); free space is `fstatvfs` on the root's descriptor.
  `HostDirBackend::open` returns the check's error instead of opening the unchecked path.
- **`DosCopy`** takes the real paths of its source and target, as `DosOpen` does, so a link inside the drive is copied from or onto its target; `RootDir::copy` checks the target is a regular file before it truncates it and refuses a copy of a file onto itself.
- **The walk without `openat2`** is chosen by a switch on the root, turned off at the first `ENOSYS` (tests set it directly); it reports a link in the middle of a path as the refused escape (`EACCES`).

**Consequences.** Warpine needs `/proc` (it already read it: `sandbox::SYSTEM_READ`, and namespaces bind it).
None of the calls used (`fstatfs`, `readlink`, `chmod`, `utimensat`, the `*xattr` calls) is on a seccomp role's deny list; `fstatfs` stands in for `statfs`.
Accepted limits:
hard links and bind mounts the host user puts inside a drive stay reachable (the kernel's walk cannot tell them from the drive's own files); a host path the backend gives other modules (`to_host_path`:
DLL loading, help and message files, profiles) is still opened by name (`doc/TODOs.md`); a link's sidecars are kept under the link's name while its extended attributes are the target's.

**Warpine's choices (unverified):** the caps; `ERROR_DISK_FULL` past the EA cap; no sidecar for a drive's root.

**Tests:**
`vfs_beneath.rs` (every test with both walks, `both_walks`;
`a_status_is_changed_through_the_descriptor`, `small_files_are_regular_capped_and_reached_beneath`, `names_that_are_not_utf8_are_listed`, `a_link_swapped_in_never_leads_out_of_the_drive`),
`vfs_hostdir.rs` (`drive_helper_files_are_written_beneath_the_root`, `a_status_is_never_changed_through_a_link_out`, `a_link_inside_the_drive_is_copied_from_and_onto`, `a_drive_works_without_openat2`),
`file_attrs.rs` `a_sidecar_is_never_written_through_a_link`;
`samples/link_copy_test` (9 checks) and `test_links_in_a_drive_are_copied_and_links_out_refused`.

## Addendum (2026-12-10): drive files read and written by descriptor

`to_host_path` gave other modules a host path that was checked, which they then opened by name.
A link swapped in after the check could lead such an open outside the drive (code review 2026-12-08).
These modules now read and write a drive's files through descriptors opened beneath its root (`vfs_beneath.rs`):

- **DLLs and programs on a drive:** `ModuleFile::OnDrive` is read whole through the drive's backend (`read_whole_file`); its host path only names it for the debugger's library list and in messages.
- **The `%ETC%` files:** read through the backend (`read_whole_file`, at most `MAX_DB_FILE`; a larger file is refused, where it was cut).
- **A copy between drives:** streamed from one backend's open file to the other's (`copy_between`), so a package's file can be copied to another drive too. A copy within a drive was already the backend's.
- **CMD's `TYPE`, redirection and `COPY a+b`:** `VfsBackend::open_host_file` (`HostOpen::Read` / `Write { append }`), which opens the checked path beneath the root with its last name not followed.

Help and message files and the profiles already read through the backends.

**Still by host path, by design:**
- the program a child process runs (its argv; the child opens it again through its own drives);
- Landlock's rules for a package's grants;
- path comparisons (`same_entry`, the guarded and hidden folders);
- a `.WAP` named from outside its package (`program_in_package`, passed on to the child as a path).
  Its canonical path must name the file opened beneath the drive's root (the same device and inode), so a link swapped in before the check leads nowhere.
  A swap between the check and the child's own open is left (`doc/TODOs.md`).

The bus launcher's scan of `C:\WARPINE\APPS` (`package_files`, `provider_in`) lists and reads the packages through the drive too:
through its own drive manager in the launcher, and through the shared one in a program, each package read after the drive manager's lock.

## Addendum (2026-12-13): a package named from outside it, held to its identity

- **The gap left (2026-12-10):**
  a `.WAP` named from outside its package (`C:\WARPINE\APPS\X.WAP\BIN\TOOL.EXE`) is checked beneath the drive's root, but its child opens the host path again, so a link swapped in between the check and that open was not caught.
- **The decision:**
  the starter passes the file's identity as checked (`WARPINE_PACKAGE_IDENTITY`, `<device>:<inode>`, `ProgramFile::InPackage`'s `identity`), and the child (`run_package`) compares it with the file it opens before it reads anything of it; another file, or junk in the variable, is refused (`SECURITY: not the package file its starter checked`) before any guest code runs.
  The variable is not passed further (`inherit`'s environment clean-up).
- **Not done, and why:**
  passing the opened descriptor itself (`/proc/self/fd/N`) would need the package's namespace binds and Landlock rules to follow a descriptor rather than a path; the identity check gives the same guarantee for what the child runs.
  The Landlock and namespace grants are made for the path, and a swapped file at it may be granted, but the child ends before guest code runs.
- **Tests:** `process.rs`'s package test (the identity found and passed, read back); `wap_packages_built_by_gcc_and_clang_verify` runs a package with a wrong identity and sees it refused.


## Addendum (2026-12-16): EAs past the host's xattr limit, round eight R2

- **The gap:**
  a drive that keeps EAs as host extended attributes refused an EA past the host's limit for one (ext4 keeps one block, about 4 KB; XFS and btrfs more) with `ERROR_DISK_FULL`, so a multi-size icon could not be a file's `.ICON` (round seven K7).
- **Decision:**
  such an EA goes to the file's EA sidecar (`.os2ea/<name>.ea`, the format the drives without xattrs use, its 64 KB cap kept), and an xattr of that name is removed.
  `get_ea` looks in the sidecar when the xattr is not there, `enum_ea` lists both (a name once), a later value that fits goes back to the xattr and leaves the sidecar, and renames and deletes carry or remove the EA sidecar with xattrs on too (the attribute sidecar stays a drive-without-xattrs thing).
  Unverified (`doc/unverified.md`).
- **Tests:** `eas_past_the_xattr_limit_go_to_the_sidecar`; `rexxutil_icons_pipes_messages_and_saves_through_cmd` sets the Text Editor's 17.7 KB icon.
