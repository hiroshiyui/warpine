# ADR-0009: Map OS/2 drives to host directories, with C: in the user's data directory

- **Status:** Accepted
- **Date:** 2026-03-14
- **Sources:** commit df92bba ("define VFS trait architecture …"); `src/loader/vfs.rs`, `vfs_hostdir.rs`; developer guide (VFS); commit 802e7af (tests off drive C)

## Context

OS/2 programs expect drive letters, case-insensitive HPFS names, extended attributes and OS/2 sharing and locking semantics. Warpine runs on a Linux file system.

## Decision

A `VfsBackend` trait carries the OS/2 file-system semantics; `DriveManager` maps drive letters to backends. `HostDirBackend` serves a host directory as an HPFS-like drive: case-insensitive, case-preserving lookup, long names, sharing modes, sandboxing to its root, extended attributes in xattrs or a sidecar, `fcntl` locks.

- Drive C: is `$XDG_DATA_HOME/warpine/drive_c` (by default `~/.local/share/warpine/drive_c`), created on first use.
- Tests never use the user's drive C: integration tests run Warpine with a temporary `XDG_DATA_HOME`, and unit tests mount `target/test-drive-c`.

## Consequences

- OS/2 paths never reach the host unchecked; `..` cannot leave a drive.
- The user's OS/2 files persist between runs in one place.
- Other backends (archives, network) can be added behind the same trait.

## Addendum (2026-12-08): used beneath the root

**Context.** The backend checks a host path (canonicalized, compared with the root) and then uses it by name. Between the two, the host user, or a program on the host, can replace a folder on the path with a symbolic link out of the drive, and the use follows it (code review 2026-12-03).

**Decision.** `HostDirBackend` holds the drive's root open (`vfs_beneath::RootDir`, `O_PATH | O_DIRECTORY`). Opening a file, listing a folder, copying, renaming, deleting and making a folder walk the checked path again from that descriptor with `openat2(RESOLVE_BENEATH | RESOLVE_NO_MAGICLINKS)`: the kernel refuses a walk that would leave the drive (`EXDEV`, an absolute link, `..` past the root) and Warpine reports it as `ERROR_ACCESS_DENIED`. A delete, rename or new folder acts on its last name through its parent's descriptor (`unlinkat`, `renameat`, `mkdirat`), so a link is deleted or renamed, never its target. Links that stay inside the drive keep working (relative ones; an absolute link into the drive is refused now). Without `openat2` (Linux before 5.6, `ENOSYS`) each name is opened with `O_NOFOLLOW` in turn, following no link at all.

**Consequences.** The race is closed for the calls that open, change or list; reading a path's status, attributes and EAs still goes by the checked path (`doc/TODOs.md`). No new system call is denied to the guest's seccomp role (`openat2`, `unlinkat`, `renameat`, `mkdirat` are not on its list). Tests: `vfs_beneath.rs` (operations beneath the root, a folder swapped for a link out of the drive refused for each operation, the kernel refusing the walk itself).
