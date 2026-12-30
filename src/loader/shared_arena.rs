// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Shared memory between the Warpine processes of a session (ADR-0049).
//!
//! Every OS/2 process is a host process of its own (ADR-0020), so OS/2's
//! shared memory needs host memory several guests see. The top
//! `SHARED_ARENA_SIZE` bytes of every process's guest memory, from
//! `SHARED_ARENA_BASE`, are one sealed `memfd` mapped shared over those
//! guest pages (`GuestMemory::map_shared`): the *arena*. The first process
//! of a session makes it; children inherit the descriptor
//! (`WARPINE_ARENA_FD`, close-on-exec cleared only in the child being
//! started, as for pipes) and map the same file at the same place, so a
//! shared block has one address in every process, as in OS/2.
//!
//! Which blocks exist, and which processes hold them, is the table
//! `shmem` in the session's private directory (`session_threads.rs`),
//! read and written under the directory's lock. A holder is an OS/2
//! process id; it counts while the session has a live record for it (a
//! running process, or a child being started), so a killed process's
//! blocks are released when the table is next used. A block without
//! holders is gone: its pages are punched out of the file (zero, memory
//! given back) and its range and name can be had again.
//!
//! Everything read from the table is treated as hostile: lines are parsed
//! strictly and bounded, blocks must lie in the arena without overlapping,
//! and a malformed line is dropped. The guest can write anywhere in the
//! arena (there is no paging), but the table is not in guest memory.
//!
//! The memfd is sealed against shrinking and growing, so no host access
//! through the mapping can fault past its end (a `SIGBUS` would end the
//! process). A descriptor named in `WARPINE_ARENA_FD` is used only when it
//! is such a sealed memfd of exactly the arena's size; the table's header
//! names the arena (device and inode), so a process that somehow has
//! another arena does not share blocks under the same addresses.
//!
//! Access (ADR-0049 addenda): guest code reaches only the blocks its
//! process holds, through its page tables (`arena_fault`), and so do API
//! calls through guest addresses (`GuestMemory::arena_allows`); a holder
//! may hold a block read-only. Both views change under the table's lock.

use std::collections::{BTreeMap, HashSet};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};

use log::{debug, warn};

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::guest_mem::{ArenaGuard, HeldBlock};
use super::paging::{process_pte, process_pte_at, PageAccess};
use super::session_threads::SHARED_MEM_TABLE;
pub use super::session_records::{ArenaBlock, ArenaBounds, ArenaId, ArenaTable, MAX_COMMIT_RUNS, MAX_HOLDERS, MAX_NAME_BYTES, MAX_SHARED_BLOCKS,
                                 SHAREMEM_PREFIX};
use super::session_records::{dec_u64, valid_shmem_name, ARENA_PAGE as PAGE};

/// The descriptor of the session's arena a child inherits.
pub const ARENA_FD_ENV: &str = "WARPINE_ARENA_FD";
/// Largest table file: a header and `MAX_SHARED_BLOCKS` full lines.
pub(crate) const MAX_TABLE_BYTES: usize = 64 + MAX_SHARED_BLOCKS * (3 * 9 + 2 * MAX_NAME_BYTES + 2 + MAX_HOLDERS * 11 + 1 + MAX_COMMIT_RUNS * 10);
/// The allocation flags a block keeps.
const BLOCK_FLAGS: u32 = PAG_READ | PAG_WRITE | PAG_EXECUTE | PAG_GUARD | PAG_COMMIT
    | OBJ_TILE | OBJ_GETTABLE | OBJ_GIVEABLE | OBJ_ANY;
/// Warpine's own mark on a block: a `DDEINIT` Warpine gave another
/// process for `WM_DDE_INITIATE`, which `WinDefWindowProc` may let go
/// (code review 2026-12-06: it let go of any block at `mp2`, so a forged
/// message made a program drop its own shared memory). No guest flag.
pub const GIVEN_DDEINIT: u32 = 0x4000_0000;

/// The bounds a table read from the session is held to.
const BOUNDS: ArenaBounds = ArenaBounds { arena_size: SHARED_ARENA_SIZE, flags: BLOCK_FLAGS | GIVEN_DDEINIT, max_pid: MAX_PROCESS_ID };


/// Every process id the table `bytes` names as a holder, dead ones too
/// (until a sweep drops them): ids a new process must not take.
pub fn table_holders(bytes: &[u8]) -> HashSet<u32> {
    ArenaTable::parse(bytes).blocks().iter().flat_map(|b| b.holders.iter().copied()).collect()
}

/// The canonical form of a guest's shared-memory name (`/` read as `\`,
/// upper case), or `None` when it is not a valid `\SHAREMEM\…` name.
pub fn canonical_name(name: &str) -> Option<String> {
    let n = name.replace('/', "\\").to_ascii_uppercase();
    valid_shmem_name(&n).then_some(n)
}


impl ArenaBlock {

    /// The guest address of the block.
    pub fn addr(&self) -> u32 { SHARED_ARENA_BASE + self.offset }

    pub fn end(&self) -> u32 { self.offset + self.size }

    /// Whether process `pid` holds the block.
    pub fn held_by(&self, pid: u32) -> bool { self.holders.binary_search(&pid).is_ok() }

    /// What process `pid`'s guest code may do with the block's pages
    /// (ADR-0049 addendum): nothing unless it holds it; write when the
    /// block allows it and `pid` did not get it read-only; read otherwise;
    /// execute when the block was allocated with `PAG_EXECUTE` (ADR-0131;
    /// `PAG_EXECUTE` alone reads too).
    pub fn access_of(&self, pid: u32) -> PageAccess {
        if !self.held_by(pid) {
            return PageAccess::None;
        }
        let write = self.flags & PAG_WRITE != 0 && self.read_only.binary_search(&pid).is_err();
        PageAccess::of(true, write, self.flags & PAG_EXECUTE != 0)
    }
}

/// What this process made of shared pages with `DosSetMem` (ADR-0247): an
/// arena page to its access bits and guard, instead of the block's. The
/// pages committed are the block's, for every holder; the access is each
/// process's own, as its page tables are.
pub type Protections = BTreeMap<u32, u32>;

/// The pages of `block` for its holder `pid`, as runs of arena pages
/// (first, end) in one state: `PAG_COMMIT`, the access and the guard, or 0
/// for pages not committed.
fn page_states(block: &ArenaBlock, pid: u32, own: &Protections) -> Vec<(u32, u32, u32)> {
    let (first, end) = (block.offset / PAGE, block.end() / PAGE);
    let usual = PAG_COMMIT | access_bits(block.access_of(pid)) | block.flags & PAG_GUARD;
    let mut runs: Vec<(u32, u32, u32)> = Vec::new();
    let mut add = |a: u32, b: u32, state: u32| {
        if a >= b { return; }
        match runs.last_mut() {
            Some(last) if last.1 == a && last.2 == state => last.1 = b,
            _ => runs.push((a, b, state)),
        }
    };
    let mut at = first;
    for &(run, count) in &block.committed {
        let (a, b) = (first + run, first + run + count);
        add(at, a, 0);
        at = a;
        for (&page, &state) in own.range(a..b) {
            add(at, page, usual);
            add(page, page + 1, PAG_COMMIT | state);
            at = page + 1;
        }
        add(at, b, usual);
        at = b;
    }
    add(at, end, 0);
    runs
}

/// `PAG_READ`, `PAG_WRITE` and `PAG_EXECUTE` of `access`.
fn access_bits(access: PageAccess) -> u32 {
    let bit = |on: bool, bit: u32| if on { bit } else { 0 };
    bit(access.present(), PAG_READ) | bit(access.writable(), PAG_WRITE) | bit(access.executable(), PAG_EXECUTE)
}

/// What a page in `state` lets the program do.
fn access_in(state: u32) -> PageAccess {
    if state & PAG_COMMIT == 0 || state & PAG_GUARD != 0 { return PageAccess::None; }
    PageAccess::of(state & PAG_READ != 0, state & PAG_WRITE != 0, state & PAG_EXECUTE != 0)
}

/// What a get or give asks: the holder to add.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldError {
    /// No block starts at that address.
    NoBlock,
    /// The block has `MAX_HOLDERS` already.
    Full,
}

impl HoldError {
    /// What the calls that add a holder answer.
    fn answer(self) -> u32 {
        match self {
            Self::NoBlock => ERROR_INVALID_ADDRESS,
            Self::Full => ERROR_NOT_ENOUGH_MEMORY,
        }
    }
}

impl ArenaTable {
    /// The table in `bytes`, held to this loader's bounds
    /// ([`ArenaTable::decode`]).
    pub fn parse(bytes: &[u8]) -> ArenaTable { ArenaTable::decode(bytes, &BOUNDS) }

    pub fn blocks(&self) -> &[ArenaBlock] { &self.blocks }

    /// Drop holders that are not `live`; the ranges (offset, size) of
    /// blocks left without holders, which are gone.
    pub fn sweep(&mut self, live: &HashSet<u32>) -> Vec<(u32, u32)> {
        let mut freed = Vec::new();
        self.blocks.retain_mut(|b| {
            b.holders.retain(|p| live.contains(p));
            b.read_only.retain(|p| live.contains(p));
            if b.holders.is_empty() { freed.push((b.offset, b.size)); }
            !b.holders.is_empty()
        });
        freed
    }

    /// A new block of `size` bytes (rounded up to pages) held by `holder`,
    /// at the lowest free range that fits; its offset (`None`: no room).
    pub fn alloc(&mut self, size: u32, flags: u32, name: Option<String>, holder: u32) -> Option<u32> {
        self.alloc_aligned(size, flags, name, holder, PAGE)
    }

    /// [`Self::alloc`] at an offset that is a multiple of `align` (a page
    /// multiple: `TILE_SIZE` for a block 16-bit code reaches through a
    /// tiled selector, ADR-0134).
    pub fn alloc_aligned(&mut self, size: u32, flags: u32, name: Option<String>, holder: u32, align: u32) -> Option<u32> {
        if self.blocks.len() >= MAX_SHARED_BLOCKS || size == 0 { return None; }
        let size = size.checked_add(PAGE - 1)? & !(PAGE - 1);
        let mut at = 0u32;
        let mut index = self.blocks.len();
        for (i, b) in self.blocks.iter().enumerate() {
            if b.offset >= at && b.offset - at >= size { index = i; break; }
            at = b.end().checked_next_multiple_of(align)?;
        }
        if index == self.blocks.len() && SHARED_ARENA_SIZE.saturating_sub(at) < size { return None; }
        let committed = if flags & PAG_COMMIT != 0 { vec![(0, size / PAGE)] } else { Vec::new() };
        self.blocks.insert(index, ArenaBlock {
            offset: at, size, flags: flags & BLOCK_FLAGS, name, holders: vec![holder], read_only: Vec::new(), committed,
        });
        Some(at)
    }

    /// Mark the block at `offset` a `DDEINIT` Warpine gave ([`GIVEN_DDEINIT`]).
    pub fn mark_given_ddeinit(&mut self, offset: u32) {
        if let Some(b) = self.blocks.iter_mut().find(|b| b.offset == offset) { b.flags |= GIVEN_DDEINIT; }
    }

    pub fn by_name(&self, name: &str) -> Option<&ArenaBlock> {
        self.blocks.iter().find(|b| b.name.as_deref() == Some(name))
    }

    pub fn at(&self, offset: u32) -> Option<&ArenaBlock> {
        self.blocks.iter().find(|b| b.offset == offset)
    }

    /// The block holding byte `offset` of the arena.
    pub fn containing(&self, offset: u32) -> Option<&ArenaBlock> {
        self.blocks.iter().find(|b| (b.offset..b.end()).contains(&offset))
    }

    /// Add `pid` to the holders of the block at `offset`, with the block's
    /// access (already one: no change but the access, see [`Self::hold_as`]).
    pub fn hold(&mut self, offset: u32, pid: u32) -> Result<(), HoldError> {
        self.hold_as(offset, pid, true)
    }

    /// Add `pid` to the holders of the block at `offset`; it may write the
    /// block (if the block allows it) when `write`. A holder asking again
    /// keeps the larger access (unverified).
    pub fn hold_as(&mut self, offset: u32, pid: u32, write: bool) -> Result<(), HoldError> {
        let b = self.blocks.iter_mut().find(|b| b.offset == offset).ok_or(HoldError::NoBlock)?;
        let reads = b.read_only.binary_search(&pid);
        match b.holders.binary_search(&pid) {
            Ok(_) => {
                if write && let Ok(i) = reads { b.read_only.remove(i); }
            }
            Err(i) => {
                if b.holders.len() >= MAX_HOLDERS { return Err(HoldError::Full); }
                b.holders.insert(i, pid);
                if !write && let Err(j) = reads { b.read_only.insert(j, pid); }
            }
        }
        Ok(())
    }

    /// `pid` lets the block at `offset` go: `None` when it does not hold
    /// it; else the block's range when that was the last holder.
    pub fn release(&mut self, offset: u32, pid: u32) -> Option<Option<(u32, u32)>> {
        let i = self.blocks.iter().position(|b| b.offset == offset)?;
        let b = &mut self.blocks[i];
        let at = b.holders.binary_search(&pid).ok()?;
        b.holders.remove(at);
        b.read_only.retain(|&p| p != pid);
        if b.holders.is_empty() {
            let b = self.blocks.remove(i);
            return Some(Some((b.offset, b.size)));
        }
        Some(None)
    }

    /// `pid` ends: it lets all its blocks go; the ranges of those gone.
    pub fn release_all(&mut self, pid: u32) -> Vec<(u32, u32)> {
        let offsets: Vec<u32> = self.blocks.iter().filter(|b| b.holders.contains(&pid)).map(|b| b.offset).collect();
        offsets.into_iter().filter_map(|o| self.release(o, pid).flatten()).collect()
    }
}

// ── The arena's host memory ──────────────────────────────────────────────

/// The seals an arena memfd carries: its size cannot change, nor its seals.
const ARENA_SEALS: libc::c_int = libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL;

/// The session's arena: a sealed memfd of `SHARED_ARENA_SIZE` bytes.
#[derive(Debug)]
pub struct Arena {
    fd: OwnedFd,
    id: ArenaId,
}

impl Arena {
    /// A new, zero arena.
    pub fn create() -> std::io::Result<Arena> {
        // SAFETY: the name is a NUL-terminated literal; memfd_create has no
        // other preconditions.
        let raw = unsafe {
            libc::memfd_create(c"warpine-shared-arena".as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING)
        };
        if raw < 0 { return Err(std::io::Error::last_os_error()); }
        // SAFETY: memfd_create returned a new descriptor that nothing else owns.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let file = std::fs::File::from(fd);
        file.set_len(u64::from(SHARED_ARENA_SIZE))?;
        let fd = OwnedFd::from(file);
        // SAFETY: fcntl on a descriptor this function owns.
        if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_ADD_SEALS, ARENA_SEALS) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Self::from_fd(fd)
    }

    /// The arena a parent passed in `WARPINE_ARENA_FD` (`Ok(None)`: none).
    pub fn from_env() -> std::io::Result<Option<Arena>> {
        let Some(text) = std::env::var_os(ARENA_FD_ENV) else { return Ok(None) };
        let fd = text.to_str().and_then(dec_u64).and_then(|n| RawFd::try_from(n).ok())
            .filter(|&n| n > 2)
            .ok_or_else(|| std::io::Error::other("malformed WARPINE_ARENA_FD"))?;
        // SAFETY: fcntl on any number is safe; it fails for a closed one.
        let fd_flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if fd_flags < 0 { return Err(std::io::Error::last_os_error()); }
        // SAFETY: the descriptor is open (F_GETFD succeeded) and was handed
        // to this process for the arena alone: nothing else in it uses the
        // number. It is closed on exec again from here on.
        let fd = unsafe {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            OwnedFd::from_raw_fd(fd)
        };
        Self::from_fd(fd).map(Some)
    }

    /// `fd` as an arena, inherited or handed over by another process of
    /// the login (`segment_share.rs`): a regular file of the arena's size
    /// carrying the arena's seals.
    pub fn from_fd(fd: OwnedFd) -> std::io::Result<Arena> {
        // SAFETY: fcntl on a descriptor owned by `fd`.
        let seals = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GET_SEALS) };
        if seals < 0 || seals & ARENA_SEALS != ARENA_SEALS {
            return Err(std::io::Error::other("the arena is not a sealed memfd"));
        }
        let meta = std::fs::File::from(fd.try_clone()?).metadata()?;
        use std::os::unix::fs::MetadataExt;
        if !meta.is_file() || meta.len() != u64::from(SHARED_ARENA_SIZE) {
            return Err(std::io::Error::other("the arena has the wrong size"));
        }
        Ok(Arena { id: (meta.dev(), meta.ino()), fd })
    }

    pub fn id(&self) -> ArenaId { self.id }

    pub fn fd(&self) -> BorrowedFd<'_> { self.fd.as_fd() }

    /// Zero `size` bytes at `offset` and give their memory back (the
    /// pages are punched out of the file; every mapping reads zeros).
    pub fn zero(&self, offset: u32, size: u32) {
        // SAFETY: fallocate on a descriptor this arena owns; the range lies
        // inside the file (callers pass blocks of the table, which are
        // bounded by the arena), and KEEP_SIZE leaves its size alone.
        let r = unsafe {
            libc::fallocate(self.fd.as_raw_fd(), libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE,
                libc::off_t::from(offset), libc::off_t::from(size))
        };
        if r != 0 {
            warn!("shared arena: cannot clear {size} bytes at {offset:#x}: {}", std::io::Error::last_os_error());
        }
    }

    /// Pass the arena to the child `cmd` starts: the variable, and close-on-
    /// exec cleared on the descriptor in the forked child only.
    pub fn pass_to(&self, cmd: &mut std::process::Command) {
        use std::os::unix::process::CommandExt;
        let fd = self.fd.as_raw_fd();
        cmd.env(ARENA_FD_ENV, fd.to_string());
        // SAFETY: the hook runs in the forked child before `exec` and only
        // calls fcntl (async-signal-safe) on a descriptor the arena keeps
        // open for the life of the process.
        unsafe {
            cmd.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
}

// ── The session's table ──────────────────────────────────────────────────

/// Why the table cannot be used.
#[derive(Debug)]
pub struct TableUnavailable;

impl super::SharedState {
    /// Run `f` on the session's shared-memory table, with the OS/2 process
    /// ids of the session's live processes, after dropping dead holders;
    /// the table is written back when `f` changed it, and the memory of
    /// blocks gone (by the sweep or by `f`, which adds their ranges to the
    /// vector it gets) is given back.
    pub fn with_arena_table<R>(&self, f: impl FnOnce(&mut ArenaTable, &HashSet<u32>, &mut Vec<(u32, u32)>) -> R)
        -> Result<R, TableUnavailable>
    {
        self.with_arena_tables(|table, live, freed, _| f(table, live, freed))
    }

    /// `with_arena_table`, `f` also getting the session's tables (under the
    /// same lock). Blocks gone take the shared suballocation pools in them
    /// along (`suballoc::forget_shared_pools`), so a block given out again
    /// at the same place starts without one.
    pub fn with_arena_tables<R>(&self,
        f: impl FnOnce(&mut ArenaTable, &HashSet<u32>, &mut Vec<(u32, u32)>, &super::session_threads::SessionTables) -> R)
        -> Result<R, TableUnavailable>
    {
        let arena = self.arena.get().ok_or(TableUnavailable)?;
        let slots = self.thread_slots.lock_or_recover();
        let session = slots.session().ok_or(TableUnavailable)?;
        let run = || -> std::io::Result<R> {
            let t = session.tables()?;
            let bytes = t.read(SHARED_MEM_TABLE, MAX_TABLE_BYTES)?.unwrap_or_default();
            let mut table = ArenaTable::parse(&bytes);
            let live = t.live_processes()?;
            let mut freed = Vec::new();
            if table.arena != Some(arena.id()) {
                // Another arena's blocks mean nothing here: take the table
                // over only when they are all gone.
                let mut theirs = table.clone();
                theirs.sweep(&live);
                if !theirs.blocks.is_empty() {
                    return Err(std::io::Error::other("the session's table belongs to another arena"));
                }
                table = ArenaTable { arena: Some(arena.id()), blocks: Vec::new() };
            } else {
                freed = table.sweep(&live);
            }
            let before = table.clone();
            let r = f(&mut table, &live, &mut freed, &t);
            // All of this under the lock (security audit 2026-11-25): another
            // process may take a range as soon as it is released, so this
            // process's guest code loses the blocks it let go before the
            // table says so, its API calls lose them before the lock goes
            // (a refresh read earlier is then not kept, `GuestMemory::
            // set_arena_holds`), and their memory is zeroed.
            let me = self.process_id();
            // A vCPU that may still reach them keeps them this process's:
            // the table is not written, and the call fails.
            let lost = lost_blocks(&before, &table, me);
            if !self.unmap_arena_blocks(&lost) {
                return Err(std::io::Error::other("a vCPU did not leave guest code for a TLB shootdown"));
            }
            if table != before || !freed.is_empty() || bytes.is_empty() {
                t.write(SHARED_MEM_TABLE, &table.encode())?;
            }
            {
                let mut own = self.arena_access.lock_or_recover();
                for &(offset, size) in &lost {
                    own.retain(|&page, _| !(offset / PAGE..(offset + size) / PAGE).contains(&page));
                }
                self.guest_mem.set_arena_holds(held_blocks(&table, me, &own));
            }
            if !freed.is_empty() {
                super::suballoc::forget_shared_pools(&t, &freed)?;
            }
            for (offset, size) in freed {
                arena.zero(offset, size);
            }
            Ok(r)
        };
        match run() {
            Ok(r) => Ok(r),
            Err(e) => {
                warn!("shared arena: the session's table cannot be used: {e}");
                Err(TableUnavailable)
            }
        }
    }

    /// This process's guest code no longer reaches the blocks at `ranges`
    /// (offset, size), which it let go: their pages leave the process
    /// tables and every vCPU's TLB (ADR-0049 addendum). False when a vCPU
    /// did not flush in time (`shoot_down_tlbs`): the blocks must then
    /// not be given back, as another process could be given them, and
    /// their pages are put back as they were, so that the process tables
    /// agree with the holds, which still name the blocks (review of
    /// c390ac8f).
    #[must_use = "false: the blocks may still be reached"]
    fn unmap_arena_blocks(&self, ranges: &[(u32, u32)]) -> bool {
        if ranges.is_empty() || !self.process_tables_ready.load(std::sync::atomic::Ordering::Acquire) {
            return true;
        }
        let mut was = Vec::new();
        for &(offset, size) in ranges {
            for page in (offset..offset.saturating_add(size)).step_by(PAGE as usize) {
                let addr = SHARED_ARENA_BASE + page;
                if let Some(at) = process_pte_at(addr) {
                    if let Some(old) = self.guest_mem.read::<u64>(at) { was.push((at, old)); }
                    self.guest_mem.write_system::<u64>(at, process_pte(addr, PageAccess::None));
                }
            }
        }
        if self.shoot_down_tlbs() {
            return true;
        }
        // Still this process's: mapped as before. A vCPU that flushed
        // meanwhile faults on them and maps them again (`arena_fault`).
        for (at, old) in was {
            self.guest_mem.write_system::<u64>(at, old);
        }
        false
    }

    /// Map the session's arena over the top of guest memory: the one a
    /// parent passed, the one another process of the login handed over
    /// (`given`, `segment_share.rs`), or a new one for the first process
    /// of a session. Without a session (or when anything fails) shared
    /// memory stays within this process.
    pub fn attach_shared_arena(&self, given: Option<OwnedFd>) {
        if self.thread_slots.lock_or_recover().session().is_none() { return; }
        let given = given.and_then(|fd| Arena::from_fd(fd)
            .inspect_err(|e| warn!("shared arena: the one handed over is unusable ({e}); making one"))
            .ok());
        let arena = match given.map(Ok).or_else(|| Arena::from_env().transpose()) {
            Some(Ok(a)) => a,
            None => match Arena::create() {
                Ok(a) => a,
                Err(e) => { warn!("shared arena: cannot make one: {e}"); return; }
            },
            Some(Err(e)) => {
                warn!("shared arena: the one passed on is unusable ({e}); shared memory stays in this process");
                return;
            }
        };
        if let Err(e) = self.guest_mem.map_shared(SHARED_ARENA_BASE, SHARED_ARENA_SIZE as usize, arena.fd()) {
            warn!("shared arena: cannot map it: {e}");
            return;
        }
        let id = arena.id();
        let _ = self.arena.set(arena);
        // From now on API calls reach only the blocks this process holds
        // (ADR-0049 addendum); a miss reads the table again, unlocked.
        let table = self.thread_slots.lock_or_recover().session().map(|s| s.dir_path().join(SHARED_MEM_TABLE));
        if let Some(table) = table {
            let me = self.process_id();
            let own = self.arena_access.clone();
            self.guest_mem.guard_arena(ArenaGuard::new(
                Vec::new(),
                Box::new(move || held_in_table_file(&table, id, me, &own.lock_or_recover())),
            ));
        }
        // Make sure the table is this arena's (or say why not).
        if self.with_arena_table(|_, _, _| ()).is_err() {
            warn!("shared arena: shared memory with the other processes of the session is not available");
        }
        debug!("shared arena mapped at {SHARED_ARENA_BASE:#x}");
    }

    /// This process ends: it lets all its shared blocks go.
    pub fn release_shared_arena(&self) {
        // Another process of the login serves the segments from now on.
        super::segment_share::stop_serving();
        let me = self.process_id();
        let _ = self.with_arena_table(|t, _, freed| freed.extend(t.release_all(me)));
    }
}

/// The blocks `pid` held in `before` and no longer holds in `after`, as
/// (offset, size): their pages must leave its tables.
fn lost_blocks(before: &ArenaTable, after: &ArenaTable, pid: u32) -> Vec<(u32, u32)> {
    before.blocks.iter()
        .filter(|b| b.held_by(pid))
        .filter(|b| !after.at(b.offset).is_some_and(|a| a.size == b.size && a.held_by(pid)))
        .map(|b| (b.offset, b.size))
        .collect()
}

/// The committed pages of the blocks `pid` holds in `table`, as guest
/// addresses with their write access (`GuestMemory::arena_allows`). A
/// guard does not stop a call, as it does not for the program's own memory.
fn held_blocks(table: &ArenaTable, pid: u32, own: &Protections) -> Vec<HeldBlock> {
    table.blocks.iter()
        .filter(|b| b.held_by(pid))
        .flat_map(|b| page_states(b, pid, own))
        .filter(|&(_, _, state)| state & PAG_COMMIT != 0)
        .map(|(a, b, state)| (SHARED_ARENA_BASE + a * PAGE, SHARED_ARENA_BASE + b * PAGE, state & PAG_WRITE != 0))
        .collect()
}

/// [`held_blocks`] of the table file at `path`, read without the
/// session's lock (the file is replaced by rename, so the read sees one
/// version), for arena `id`: none when the table is another arena's.
/// `None` when the file cannot be read.
fn held_in_table_file(path: &std::path::Path, id: ArenaId, pid: u32, own: &Protections) -> Option<Vec<HeldBlock>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new().read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).ok()?;
    if !f.metadata().ok()?.is_file() { return None; }
    let mut bytes = Vec::new();
    f.take(MAX_TABLE_BYTES as u64).read_to_end(&mut bytes).ok()?;
    let table = ArenaTable::parse(&bytes);
    Some(if table.arena == Some(id) { held_blocks(&table, pid, own) } else { Vec::new() })
}

/// Whether guest address `addr` lies in the arena.
pub fn in_arena(addr: u32) -> bool {
    (SHARED_ARENA_BASE..SHARED_ARENA_BASE.wrapping_add(SHARED_ARENA_SIZE)).contains(&addr)
}

// ── The API calls on the arena ───────────────────────────────────────────

impl super::Loader {
    /// `DosAllocSharedMem` in the arena; `None` when the session's table
    /// cannot be used (the caller then allocates within the process).
    pub(super) fn arena_alloc(&self, ppb: u32, name: Option<String>, cb: u32, flag: u32) -> Option<u32> {
        if !self.guest_output_ok(ppb, 4) { return Some(ERROR_INVALID_PARAMETER); }
        // OBJ_TILE: a block 16-bit code reaches through a tiled selector
        // starts a tile (ADR-0134).
        let align = if flag & OBJ_TILE != 0 { TILE_SIZE } else { PAGE };
        Some(match self.arena_alloc_at(name, cb, flag, align)? {
            Ok(addr) => {
                self.write_out::<u32>(ppb, addr);
                NO_ERROR
            }
            Err(e) => e,
        })
    }

    /// A new block in the arena at a multiple of `align`, held by this
    /// process: its address, or an error code; `None` when the session's
    /// table cannot be used.
    pub(crate) fn arena_alloc_at(&self, name: Option<String>, cb: u32, flag: u32, align: u32) -> Option<Result<u32, u32>> {
        let me = self.shared.process_id();
        let r = self.shared.with_arena_table(|t, _, _| {
            if let Some(n) = &name && t.by_name(n).is_some() {
                return Err(ERROR_ALREADY_EXISTS);
            }
            let offset = t.alloc_aligned(cb, flag, name, me, align).ok_or(ERROR_NOT_ENOUGH_MEMORY)?;
            // Zero whatever a block there before left behind, under the
            // lock: after it, another holder (a named block's) may already
            // have written it (security audit 2026-11-25).
            if let (Some(arena), Some(size)) = (self.shared.arena.get(), t.at(offset).map(|b| b.size)) {
                arena.zero(offset, size);
            }
            Ok(offset)
        }).ok()?;
        Some(r.map(|offset| SHARED_ARENA_BASE + offset))
    }

    /// `DosGetNamedSharedMem` in the arena (`name` canonical); the caller
    /// may write the block only when `flag` has `PAG_WRITE`.
    pub(super) fn arena_get_named(&self, ppb: u32, name: &str, flag: u32) -> Option<u32> {
        if !self.guest_output_ok(ppb, 4) { return Some(ERROR_INVALID_PARAMETER); }
        Some(match self.arena_get_named_at(name, flag)? {
            Ok(addr) => { self.write_out::<u32>(ppb, addr); NO_ERROR }
            Err(e) => e,
        })
    }

    /// The named block `name` held by this process too: its address and
    /// size, or an error code; `None` without a session table.
    pub(crate) fn arena_get_named_at(&self, name: &str, flag: u32) -> Option<Result<u32, u32>> {
        let me = self.shared.process_id();
        let r = self.shared.with_arena_table(|t, _, _| {
            // (Write access to a read-only block is not had, without an
            // error: the page lists none for it.)
            let offset = t.by_name(name).map(|b| b.offset).ok_or(ERROR_FILE_NOT_FOUND)?;
            t.hold_as(offset, me, flag & PAG_WRITE != 0).map_err(HoldError::answer)?;
            Ok(offset)
        }).ok()?;
        Some(r.map(|offset| SHARED_ARENA_BASE + offset))
    }

    /// `DosGetSharedMem` in the arena: the block at `pb` must be gettable;
    /// the caller may write it only when `flag` has `PAG_WRITE`.
    pub(super) fn arena_get(&self, pb: u32, flag: u32) -> Option<u32> {
        let me = self.shared.process_id();
        let offset = pb.wrapping_sub(SHARED_ARENA_BASE);
        let r = self.shared.with_arena_table(|t, _, _| {
            let block = t.at(offset).ok_or(ERROR_INVALID_ADDRESS)?;
            if block.flags & OBJ_GETTABLE == 0 || flag & PAG_WRITE != 0 && block.flags & PAG_WRITE == 0 {
                return Err(ERROR_ACCESS_DENIED);
            }
            t.hold_as(offset, me, flag & PAG_WRITE != 0).map_err(HoldError::answer)
        }).ok()?;
        Some(r.err().unwrap_or(NO_ERROR))
    }

    /// `DosGiveSharedMem` in the arena: the caller must hold a giveable
    /// block at `pb`; `pid` must be a live process of the session (or a
    /// child being started).
    pub(super) fn arena_give(&self, pb: u32, pid: u32, perm: u32) -> Option<u32> {
        let me = self.shared.process_id();
        let offset = pb.wrapping_sub(SHARED_ARENA_BASE);
        let r = self.shared.with_arena_table(|t, live, _| {
            let block = t.at(offset).filter(|b| b.holders.contains(&me)).ok_or(ERROR_INVALID_ADDRESS)?;
            if block.flags & OBJ_GIVEABLE == 0 || perm & !block.flags != 0 {
                return Err(ERROR_ACCESS_DENIED);
            }
            // No more than the giver has: a holder that may only read the
            // block cannot give write access (code review 2026-12-03;
            // unverified, the reference does not say).
            if perm & PAG_WRITE != 0 && block.read_only.binary_search(&me).is_ok() {
                return Err(ERROR_ACCESS_DENIED);
            }
            if pid == me { return Ok(()); }
            if pid == 0 || !live.contains(&pid) { return Err(ERROR_INVALID_PROCID); }
            t.hold_as(offset, pid, perm & PAG_WRITE != 0).map_err(HoldError::answer)
        }).ok()?;
        Some(r.err().unwrap_or(NO_ERROR))
    }

    /// A page fault at `addr` in the arena from guest code (a write when
    /// `write`; ADR-0049 addendum): a block this process holds comes into
    /// its tables with the access it holds it with, and the instruction
    /// runs again; anything else is an access violation. None: not in the
    /// arena, or no session table.
    pub(crate) fn arena_fault(&self, addr: u32, write: bool, fetch: bool) -> Option<super::vmem::FaultKind> {
        use super::vmem::FaultKind;
        if !in_arena(addr) { return None; }
        let me = self.shared.process_id();
        let offset = addr - SHARED_ARENA_BASE;
        let pte = process_pte_at(addr)?;
        // The pages are written under the table's lock, as a free unmaps
        // them under it: written after it, they could outlive the block's
        // release by another thread (security audit 2026-11-25, H1).
        self.shared.with_arena_table(|t, _, _| {
            let Some(block) = t.containing(offset).filter(|b| b.held_by(me)) else { return FaultKind::Violation };
            let mut own = self.shared.arena_access.lock_or_recover();
            let runs = page_states(block, me, &own);
            let page = offset / PAGE;
            let state = runs.iter().find(|r| (r.0..r.1).contains(&page)).map_or(0, |r| r.2);
            let map = |page: u32, access: PageAccess| {
                let a = SHARED_ARENA_BASE + page * PAGE;
                if let Some(at) = process_pte_at(a) { self.system_write::<u64>(at, process_pte(a, access)); }
            };
            if state & PAG_COMMIT != 0 && state & PAG_GUARD != 0 {
                own.insert(page, state & FPERM);
                map(page, access_in(state & !PAG_GUARD));
                return FaultKind::Guard;
            }
            let access = access_in(state);
            if !access.present() || write && !access.writable() || fetch && !access.executable() {
                return FaultKind::Violation;
            }
            if self.system_read::<u64>(pte).is_some_and(|e| e == process_pte(addr & !(PAGE - 1), access)) {
                // Mapped meanwhile by another thread, or a stale TLB entry.
                return FaultKind::Retry;
            }
            for (a, b, state) in runs {
                let access = access_in(state);
                if access.present() { (a..b).for_each(|page| map(page, access)); }
            }
            FaultKind::Retry
        }).ok()
    }

    /// `DosSetMem` in the arena (ADR-0247): pages are committed for every
    /// holder, and their access is this process's own, no more than it
    /// holds the block with. Shared pages are never decommitted. None: not
    /// in the arena, or no session table.
    pub(crate) fn arena_set_mem(&self, pb: u32, cb: u32, flag: u32) -> Option<u32> {
        if !in_arena(pb) || self.shared.arena.get().is_none() { return None; }
        let me = self.shared.process_id();
        let offset = pb - SHARED_ARENA_BASE;
        let before = self.shared.arena_access.lock_or_recover().clone();
        let done = self.shared.with_arena_table(|t, _, _| -> Result<bool, u32> {
            let block = t.blocks.iter_mut().find(|b| b.held_by(me) && (b.offset..b.end()).contains(&offset)).ok_or(ERROR_INVALID_ADDRESS)?;
            let held = access_bits(block.access_of(me));
            let to = super::page_map::set_request(flag, held)?;
            let end = offset.checked_add(cb).filter(|&end| cb != 0 && end <= block.end())
                .ok_or(if cb == 0 { ERROR_INVALID_PARAMETER } else { ERROR_CROSSES_OBJECT_BOUNDARY })?;
            // Never decommitted, and not more than it is held with.
            let Some(state) = to.filter(|s| s & PAG_WRITE & !held == 0) else { return Err(ERROR_ACCESS_DENIED) };
            let (first, end) = (offset / PAGE, end.div_ceil(PAGE));
            let (run, count) = (first - block.offset / PAGE, end - first);
            let there = block.committed_in(run, count);
            if there != if flag & PAG_COMMIT != 0 { 0 } else { count } { return Err(ERROR_ACCESS_DENIED); }
            if flag & PAG_COMMIT != 0 && !block.commit(run, count) { return Err(ERROR_NOT_ENOUGH_MEMORY); }
            let mut own = self.shared.arena_access.lock_or_recover();
            own.extend((first..end).map(|page| (page, state & (FPERM | PAG_GUARD))));
            let mut lost = false;
            for page in first..end {
                let a = SHARED_ARENA_BASE + page * PAGE;
                let Some(at) = process_pte_at(a) else { continue };
                let (was, now) = (self.system_read::<u64>(at), process_pte(a, access_in(state)));
                lost |= was.is_some_and(|w| w & 1 != 0 && w != now);
                self.system_write::<u64>(at, now);
            }
            Ok(lost)
        });
        Some(match done {
            Ok(Ok(lost)) => { if lost { self.flush_tlbs(); } NO_ERROR }
            Ok(Err(e)) => e,
            Err(_) => {
                *self.shared.arena_access.lock_or_recover() = before;
                ERROR_NOT_ENOUGH_MEMORY
            }
        })
    }

    /// `DosQueryMem` in the arena (ADR-0049 addendum): the pages of a block
    /// this process holds from `pb` on that are in one state: committed or
    /// not, `PAG_SHARED`, with the access it has, at most to the block's end
    /// (`PAG_BASE` on its first page); any other page is free to it
    /// (unverified). None: not in the arena, or no session table.
    pub(crate) fn arena_query(&self, pb: u32, cb: u32) -> Option<(u32, u32)> {
        if !in_arena(pb) || self.shared.arena.get().is_none() { return None; }
        let me = self.shared.process_id();
        let page = (pb - SHARED_ARENA_BASE) / PAGE;
        let limit = cb.div_ceil(PAGE).max(1);
        let run = self.shared.with_arena_table(|t, _, _| {
            let block = t.containing(page * PAGE).filter(|b| b.held_by(me))?;
            let own = self.shared.arena_access.lock_or_recover();
            let (_, end, state) = page_states(block, me, &own).into_iter().find(|r| (r.0..r.1).contains(&page))?;
            // Pages not committed tell the access they would get.
            let state = if state & PAG_COMMIT != 0 { state } else { access_bits(block.access_of(me)) };
            let first = if page * PAGE == block.offset { PAG_BASE } else { 0 };
            Some(((end - page).min(limit) * PAGE, PAG_SHARED | state | first))
        }).ok()?;
        Some(run.unwrap_or((PAGE, PAG_FREE)))
    }

    /// `DosFreeMem` of an arena block: the caller lets it go; it is gone
    /// once no process holds it.
    pub(super) fn arena_free(&self, pb: u32) -> Option<u32> {
        let me = self.shared.process_id();
        let offset = pb.wrapping_sub(SHARED_ARENA_BASE);
        let r = self.shared.with_arena_table(|t, _, freed| {
            let size = t.at(offset).map(|b| b.size);
            match t.release(offset, me) {
                None => Err(ERROR_INVALID_ADDRESS),
                Some(gone) => { freed.extend(gone); Ok(size.unwrap_or(0)) }
            }
        }).ok()?;
        Some(match r {
            Ok(size) => { self.shared.suballoc.lock_or_recover().forget_range(pb, size); NO_ERROR }
            Err(e) => e,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Memory below the allocator's, for a call's outputs.
    const PLACE: u32 = 0x1000;
    use crate::loader::session_records::{hex_name, unhex_name};
    use std::sync::Arc;

    fn live(pids: &[u32]) -> HashSet<u32> { pids.iter().copied().collect() }

    #[test]
    fn blocks_take_the_lowest_free_pages() {
        let mut t = ArenaTable::default();
        assert_eq!(t.alloc(1, PAG_READ, None, 1), Some(0));
        assert_eq!(t.alloc(4097, PAG_READ, None, 1), Some(0x1000));
        assert_eq!(t.alloc(4096, PAG_READ, None, 2), Some(0x3000));
        assert_eq!(t.blocks()[1].size, 0x2000, "rounded up to pages");
        assert_eq!(t.release(0x1000, 1), Some(Some((0x1000, 0x2000))));
        assert_eq!(t.alloc(4096, PAG_READ, None, 1), Some(0x1000), "first fit reuses the gap");
        assert_eq!(t.alloc(SHARED_ARENA_SIZE, PAG_READ, None, 1), None, "no room");
        assert_eq!(t.alloc(0, PAG_READ, None, 1), None);
        assert_eq!(t.alloc(u32::MAX, PAG_READ, None, 1), None);
        assert_eq!(t.blocks()[0].addr(), SHARED_ARENA_BASE);
    }

    #[test]
    fn holders_come_and_go() {
        let mut t = ArenaTable::default();
        let o = t.alloc(100, PAG_READ | OBJ_GIVEABLE, None, 5).unwrap();
        assert_eq!(t.hold(o, 7), Ok(()));
        assert_eq!(t.hold(o, 7), Ok(()), "holding twice counts once");
        assert_eq!(t.hold(0x5000, 7), Err(HoldError::NoBlock));
        assert_eq!(t.at(o).unwrap().holders, [5, 7]);
        assert_eq!(t.release(o, 9), None, "not a holder");
        assert_eq!(t.release(o, 5), Some(None));
        assert_eq!(t.release(o, 7), Some(Some((0, 0x1000))), "the last one out frees it");
        assert!(t.blocks().is_empty());
        let mut t = ArenaTable::default();
        let o = t.alloc(1, PAG_READ, None, 1).unwrap();
        for pid in 2..=MAX_HOLDERS as u32 { t.hold(o, pid).unwrap(); }
        assert_eq!(t.hold(o, 999), Err(HoldError::Full));
    }

    /// A holder's access (ADR-0049 addendum): the block's, or read only
    /// when it got the block without `PAG_WRITE`; asking again keeps the
    /// larger; a read-only block is read-only to all; the table keeps it.
    #[test]
    fn holders_have_their_own_access() {
        let mut t = ArenaTable { arena: Some((1, 2)), blocks: Vec::new() };
        let o = t.alloc(1, PAG_READ | PAG_WRITE | OBJ_GETTABLE, None, 5).unwrap();
        assert_eq!(t.at(o).unwrap().access_of(5), PageAccess::ReadWrite, "the allocator");
        assert_eq!(t.at(o).unwrap().access_of(6), PageAccess::None, "not a holder");
        t.hold_as(o, 6, false).unwrap();
        assert_eq!(t.at(o).unwrap().access_of(6), PageAccess::Read);
        let text = String::from_utf8(t.encode()).unwrap();
        assert!(text.ends_with(" - 5,6r -\n"), "{text}");
        assert_eq!(ArenaTable::parse(text.as_bytes()), t, "read-only holders round-trip");
        t.hold_as(o, 6, true).unwrap();
        assert_eq!(t.at(o).unwrap().access_of(6), PageAccess::ReadWrite, "asking again for more");
        t.hold_as(o, 6, false).unwrap();
        assert_eq!(t.at(o).unwrap().access_of(6), PageAccess::ReadWrite, "and less keeps more");
        t.hold_as(o, 7, false).unwrap();
        assert_eq!(t.release(o, 7), Some(None));
        assert!(t.at(o).unwrap().read_only.is_empty(), "a holder leaving leaves no read-only mark");
        let r = t.alloc(1, PAG_READ, None, 5).unwrap();
        assert_eq!(t.at(r).unwrap().access_of(5), PageAccess::Read, "a read-only block");
        assert_eq!(t.containing(r + 0xFFF).map(|b| b.offset), Some(r));
        assert_eq!(t.containing(r + 0x1000).map(|b| b.offset), None);
        assert!(ArenaTable::parse(b"warpine-shmem 3 1 2\n0 1000 3 - 5,x6r -\n").blocks().is_empty(), "bad holder");
    }

    /// The blocks a process stops holding are the ones whose pages leave
    /// its tables: let go, or gone; not those it still holds, nor others'.
    #[test]
    fn lost_blocks_are_those_let_go() {
        let mut t = ArenaTable::default();
        let a = t.alloc(1, PAG_READ, None, 1).unwrap();
        let b = t.alloc(0x2000, PAG_READ, None, 1).unwrap();
        let c = t.alloc(1, PAG_READ, None, 2).unwrap();
        t.hold(b, 2).unwrap();
        let before = t.clone();
        t.release(a, 1);
        t.release(b, 1);
        t.release(c, 2);
        assert_eq!(lost_blocks(&before, &t, 1), [(a, 0x1000), (b, 0x2000)]);
        assert_eq!(lost_blocks(&before, &t, 2), [(c, 0x1000)]);
        assert!(lost_blocks(&before, &before, 1).is_empty());
    }

    #[test]
    fn dead_processes_lose_their_blocks() {
        let mut t = ArenaTable::default();
        let a = t.alloc(1, PAG_READ, Some("\\SHAREMEM\\A".into()), 1).unwrap();
        let b = t.alloc(1, PAG_READ, None, 2).unwrap();
        t.hold(b, 3).unwrap();
        assert_eq!(t.sweep(&live(&[3])), [(a, 0x1000)]);
        assert_eq!(t.at(b).unwrap().holders, [3]);
        assert!(t.by_name("\\SHAREMEM\\A").is_none(), "the name is free again");
        assert_eq!(t.release_all(3), [(b, 0x1000)]);
        assert!(t.blocks().is_empty());
    }

    #[test]
    fn tables_round_trip_and_reject_junk() {
        let mut t = ArenaTable { arena: Some((7, 42)), blocks: Vec::new() };
        t.alloc(10, PAG_READ | PAG_WRITE | OBJ_GETTABLE, Some("\\SHAREMEM\\ÄB C".into()), 3).unwrap();
        t.alloc(5000, PAG_READ, None, 4).unwrap();
        t.hold(0, 9).unwrap();
        let bytes = t.encode();
        assert_eq!(ArenaTable::parse(&bytes), t);
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.starts_with("warpine-shmem 3 7 42\n"));
        let n = hex_name("\\SHAREMEM\\X");
        let junk = format!("warpine-shmem 3 7 42\n\
            0 1000 3 - 1 0:1\n\
            800 1000 3 - 1 0:1\n\
            1000 1000 3 {n} 1 0:1\n\
            2000 1000 3 {n} 2 0:1\n\
            3000 1000 3 - 0 0:1\n\
            4000 1000 3 - x 0:1\n\
            5000 0 3 - 1 0:1\n\
            6000 1000 3 - 1 0:1 extra\n\
            7000 1000 80000000 - 1 0:1\n\
            {:x} 1000 3 - 1 0:1\n\
            8000 1000 3 41 1 0:1\n\
            9000 1000 3 - 99999999 0:1\n\
            a00 1000 3 - 1 0:1\n\
            a000 1000 3 - 1\n\
            b000 1000 3 - 1 0:2\n\
            c000 3000 3 - 1 0:1,1:1\n\
            d000 1000 3 - 1 0:0\n", SHARED_ARENA_SIZE);
        let t = ArenaTable::parse(junk.as_bytes());
        let offsets: Vec<u32> = t.blocks().iter().map(|b| b.offset).collect();
        assert_eq!(offsets, [0, 0x1000], "overlaps, duplicate names, bad holders, flags, ranges, names and committed pages dropped");
        assert_eq!(ArenaTable::parse(b"other 1\n0 1000 3 - 1\n"), ArenaTable::default());
        assert_eq!(ArenaTable::parse(b"\xff\xfe"), ArenaTable::default());
        assert_eq!(ArenaTable::parse(b"warpine-shmem 3\n").arena, None);
        assert!(ArenaTable::parse(b"warpine-shmem 2 7 42\n0 1000 3 - 1\n").blocks().is_empty(), "an older table");
    }

    #[test]
    fn names_are_canonical_shared_memory_names() {
        assert_eq!(canonical_name("\\sharemem\\a/b").as_deref(), Some("\\SHAREMEM\\A\\B"));
        assert_eq!(canonical_name("/SHAREMEM/X").as_deref(), Some("\\SHAREMEM\\X"));
        for bad in ["\\SHAREMEM\\", "\\PIPE\\X", "SHAREMEM\\X", "\\SHAREMEM\\a\nb"] {
            assert_eq!(canonical_name(bad), None, "{bad:?}");
        }
        let long = format!("\\SHAREMEM\\{}", "A".repeat(MAX_NAME_BYTES));
        assert_eq!(canonical_name(&long), None);
        assert_eq!(unhex_name("4"), None);
        assert_eq!(unhex_name("zz"), None);
    }

    /// A mock loader in a session at `dir` with an arena (not mapped: the
    /// mock's guest memory ends below it).
    fn loader_in_session(dir: &std::path::Path) -> super::super::Loader {
        use super::super::session_threads::{ThreadSession, ThreadSlots, SessionDir, Identity, proc_start_time};
        let l = super::super::Loader::new_mock();
        let pid = std::process::id();
        let me = Identity { pid, start: proc_start_time(pid).unwrap() };
        let mut s = ThreadSession::new(SessionDir::at(dir.join("s")), 64, me, Arc::new(super::super::session_threads::proc_life))
            .with_os2pid(l.shared.process_id());
        s.join(None).unwrap();
        *l.shared.thread_slots.lock_or_recover() = ThreadSlots::Session(Box::new(s));
        l.shared.arena.set(Arena::create().unwrap()).unwrap();
        l
    }

    /// Round thirty: a `DDEINIT` another program gave at its width is
    /// rewritten at this one's when its message arrives; memory that is
    /// no given `DDEINIT` is left alone.
    #[test]
    fn a_given_ddeinit_of_the_other_width_is_rewritten_for_the_receiver() {
        use super::super::pm_dde::{ddeinit_bytes, DDEINIT_ROOM, DDEINIT_SIZE, DDEINIT_WE_SIZE, WM_DDE_INITIATE, WM_DDE_INITIATEACK, WM_DDE_REQUEST};
        let d = tempfile::tempdir().unwrap();
        let l = loader_in_session(d.path());
        let ppb = DYNAMIC_ALLOC_BASE;
        assert_eq!(l.arena_alloc(ppb, None, 64, PAG_READ | PAG_WRITE | OBJ_GIVEABLE), Some(NO_ERROR));
        let at = l.guest_read::<u32>(ppb).unwrap();
        l.guest_write_bytes(at, &ddeinit_bytes(at, b"Srv", b"Sys", None, true, true)).unwrap();
        // Not marked: a forged message's block stays as it is.
        l.ddeinit_for_receiver(WM_DDE_INITIATE, at.into());
        assert_eq!(l.guest_read::<u32>(at), Some(DDEINIT_WE_SIZE as u32));
        l.shared.with_arena_table(|t, _, _| t.mark_given_ddeinit(at - SHARED_ARENA_BASE)).unwrap();
        l.ddeinit_for_receiver(WM_DDE_REQUEST, at.into());
        assert_eq!(l.guest_read::<u32>(at), Some(DDEINIT_WE_SIZE as u32), "another message");
        l.ddeinit_for_receiver(WM_DDE_INITIATE, at.into());
        let b = l.guest_read_bytes(at, DDEINIT_ROOM).unwrap();
        let word = |i: usize| u32::from_le_bytes(b[4 * i..4 * i + 4].try_into().unwrap());
        assert_eq!((word(0), word(3)), (DDEINIT_SIZE as u32, 0));
        assert_eq!((l.read_guest_string(word(1)), l.read_guest_string(word(2))), ("Srv".to_string(), "Sys".to_string()));
        // Already this program's: unchanged. An address that is none: nothing.
        l.ddeinit_for_receiver(WM_DDE_INITIATEACK, at.into());
        assert_eq!(l.guest_read_bytes(at, DDEINIT_ROOM).unwrap(), b);
        l.ddeinit_for_receiver(WM_DDE_INITIATE, 0x80_0000_0000);
    }

    /// Code review 2026-12-04: a DDEINIT another program gave, which the
    /// window procedure leaves to WinDefWindowProc, is let go; code review
    /// 2026-12-06: only such a block, not the program's own memory a
    /// forged WM_DDE_INITIATE names.
    #[test]
    fn an_unanswered_ddeinit_is_let_go() {
        let d = tempfile::tempdir().unwrap();
        let l = loader_in_session(d.path());
        let ppb = DYNAMIC_ALLOC_BASE;
        assert_eq!(l.arena_alloc(ppb, None, 64, PAG_READ | PAG_WRITE | OBJ_GIVEABLE | GIVEN_DDEINIT), Some(NO_ERROR));
        let own = l.guest_read::<u32>(ppb).unwrap();
        l.dde_default(super::super::pm_dde::WM_DDE_INITIATE, own);
        assert_eq!(l.arena_give(own, l.shared.process_id(), PAG_READ), Some(NO_ERROR), "its own block stays");
        assert_eq!(l.arena_alloc(ppb, None, 64, PAG_READ | PAG_WRITE | OBJ_GIVEABLE), Some(NO_ERROR));
        let a = l.guest_read::<u32>(ppb).unwrap();
        l.shared.with_arena_table(|t, _, _| t.mark_given_ddeinit(a - SHARED_ARENA_BASE)).unwrap();
        l.dde_default(super::super::pm_dde::WM_DDE_INITIATE, a);
        assert_eq!(l.arena_give(a, l.shared.process_id(), PAG_READ), Some(ERROR_INVALID_ADDRESS), "gone");
        assert_eq!(l.arena_alloc(ppb, None, 64, PAG_READ | PAG_WRITE | OBJ_GIVEABLE), Some(NO_ERROR));
        let b = l.guest_read::<u32>(ppb).unwrap();
        l.dde_default(0x1000, b);
        assert_eq!(l.arena_give(b, l.shared.process_id(), PAG_READ), Some(NO_ERROR), "other messages keep it");
    }

    #[test]
    fn api_calls_keep_the_session_table() {
        let d = tempfile::tempdir().unwrap();
        let l = loader_in_session(d.path());
        let ppb = DYNAMIC_ALLOC_BASE;
        let name = Some("\\SHAREMEM\\T".to_string());
        assert_eq!(l.arena_alloc(ppb, name.clone(), 100, PAG_READ | OBJ_GIVEABLE), Some(NO_ERROR));
        let a = l.guest_read::<u32>(ppb).unwrap();
        assert_eq!(a, SHARED_ARENA_BASE);
        assert_eq!(l.arena_alloc(ppb, name, 100, PAG_READ), Some(ERROR_ALREADY_EXISTS));
        assert_eq!(l.arena_alloc(0x7FFF_FFF0, None, 100, PAG_READ), Some(ERROR_INVALID_PARAMETER));
        assert_eq!(l.arena_get_named(ppb, "\\SHAREMEM\\NONE", PAG_READ | PAG_WRITE), Some(ERROR_FILE_NOT_FOUND));
        assert_eq!(l.arena_get_named(ppb + 4, "\\SHAREMEM\\T", PAG_READ | PAG_WRITE), Some(NO_ERROR));
        assert_eq!(l.guest_read::<u32>(ppb.wrapping_add(4)), Some(a));
        assert_eq!(l.arena_get(a, PAG_READ), Some(ERROR_ACCESS_DENIED), "not gettable");
        assert_eq!(l.arena_get(a + 4096, PAG_READ), Some(ERROR_INVALID_ADDRESS));
        assert_eq!(l.arena_give(a, 0x7777, PAG_READ), Some(ERROR_INVALID_PROCID));
        assert_eq!(l.arena_give(a, l.shared.process_id(), PAG_READ), Some(NO_ERROR));
        assert_eq!(l.arena_give(a, 0x7777, PAG_WRITE), Some(ERROR_ACCESS_DENIED), "more than allowed");
        let table = std::fs::read(d.path().join("s").join(SHARED_MEM_TABLE)).unwrap();
        let t = ArenaTable::parse(&table);
        assert_eq!(t.arena, Some(l.shared.arena.get().unwrap().id()));
        assert_eq!(t.blocks().len(), 1);
        assert_eq!(l.arena_free(a), Some(NO_ERROR));
        assert_eq!(l.arena_free(a), Some(ERROR_INVALID_ADDRESS));
        assert_eq!(l.arena_get_named(ppb, "\\SHAREMEM\\T", PAG_READ | PAG_WRITE), Some(ERROR_FILE_NOT_FOUND));
        // A block of a process that ended is let go.
        assert_eq!(l.arena_alloc(ppb, None, 1, PAG_READ), Some(NO_ERROR));
        l.shared.release_shared_arena();
        let t = ArenaTable::parse(&std::fs::read(d.path().join("s").join(SHARED_MEM_TABLE)).unwrap());
        assert!(t.blocks().is_empty());
        l.shared.leave_thread_session();
    }

    /// API calls reach only held blocks (ADR-0049 addendum): the guard
    /// knows this process's blocks after each change, refuses another
    /// process's block, a write to a read-only one and a block let go, and
    /// finds a block given meanwhile by reading the table again.
    #[test]
    fn host_accesses_reach_only_held_blocks() {
        let d = tempfile::tempdir().unwrap();
        let l = loader_in_session(d.path());
        let me = l.shared.process_id();
        let id = l.shared.arena.get().unwrap().id();
        let path = d.path().join("s").join(SHARED_MEM_TABLE);
        let p = path.clone();
        l.shared.guest_mem.guard_arena(ArenaGuard::new(Vec::new(), Box::new(move || held_in_table_file(&p, id, me, &Default::default()))));
        let gm = &l.shared.guest_mem;
        assert!(!gm.arena_allows(SHARED_ARENA_BASE, 4, false), "nothing held yet");
        assert!(gm.arena_allows(SHARED_ARENA_BASE - 4, 4, true), "below the arena");
        assert_eq!(l.arena_alloc(DYNAMIC_ALLOC_BASE, None, 0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE), Some(NO_ERROR));
        let a = l.guest_read::<u32>(DYNAMIC_ALLOC_BASE).unwrap();
        assert!(gm.arena_allows(a, 0x2000, true), "its own block, whole");
        assert!(!gm.arena_allows(a + 0x1FFE, 4, false), "not past its end");
        // Another process's block, then given read-only (written by hand,
        // as that process would): found on the next look.
        let mut t = ArenaTable::parse(&std::fs::read(&path).unwrap());
        let other = t.alloc(1, PAG_COMMIT | PAG_READ | PAG_WRITE, None, 0x7777).unwrap();
        std::fs::write(&path, t.encode()).unwrap();
        let b = SHARED_ARENA_BASE + other;
        assert!(!gm.arena_allows(b, 4, false), "another process's block");
        t.hold_as(other, me, false).unwrap();
        std::fs::write(&path, t.encode()).unwrap();
        assert!(gm.arena_allows(b, 4, false), "given: read");
        assert!(!gm.arena_allows(b, 4, true), "but not written");
        assert_eq!(l.arena_free(a), Some(NO_ERROR));
        assert!(!gm.arena_allows(a, 4, false), "let go");
        l.shared.leave_thread_session();
    }

    /// ADR-0247: shared pages are committed for every holder and never
    /// decommitted; their access is each process's own, at most what it
    /// holds the block with; a guard is met once.
    #[test]
    fn shared_pages_are_committed_for_all_and_protected_for_one() {
        use super::super::vmem::FaultKind::{Guard, Retry, Violation};
        const RW: u32 = PAG_READ | PAG_WRITE;
        let d = tempfile::tempdir().unwrap();
        let l = loader_in_session(d.path());
        l.shared.process_tables_ready.store(true, std::sync::atomic::Ordering::Release);
        l.shared.guest_mem.guard_arena(ArenaGuard::new(Vec::new(), Box::new(|| None)));
        assert_eq!(l.arena_alloc(PLACE, None, 4 * PAGE, RW | OBJ_GETTABLE), Some(NO_ERROR));
        let a = l.guest_read::<u32>(PLACE).unwrap();
        let page = |n: u32| a + n * PAGE;
        assert_eq!(l.arena_query(a, 9 * PAGE), Some((4 * PAGE, PAG_SHARED | PAG_BASE | RW)), "reserved, with the access it will get");
        assert_eq!(l.arena_fault(page(1), false, false), Some(Violation));
        assert!(l.guest_write::<u32>(page(1), 1).is_none(), "nor a call's write");
        assert_eq!(l.dos_set_mem(page(1), 2 * PAGE, PAG_COMMIT | PAG_DEFAULT), NO_ERROR);
        assert!(l.guest_write::<u32>(page(1), 1).is_some() && l.guest_write::<u32>(page(3), 1).is_none());
        assert_eq!((l.arena_fault(page(1), true, false), l.arena_fault(page(3), true, false)), (Some(Retry), Some(Violation)));
        assert_eq!(l.arena_query(page(1), 9 * PAGE), Some((2 * PAGE, PAG_SHARED | PAG_COMMIT | RW)));
        // Another process that gets it finds them committed.
        l.shared.with_arena_table(|t, _, _| {
            let mut b = t.at(a - SHARED_ARENA_BASE).unwrap().clone();
            b.holders.push(0x7777);
            assert_eq!(page_states(&b, 0x7777, &Default::default()).iter().map(|r| r.2 & PAG_COMMIT).collect::<Vec<_>>(), [0, PAG_COMMIT, 0]);
        }).unwrap();
        for (at, cb, flag, rc) in [(1, 1, PAG_COMMIT | RW, ERROR_ACCESS_DENIED), (1, 1, PAG_DECOMMIT, ERROR_ACCESS_DENIED), (0, 1, PAG_READ, ERROR_ACCESS_DENIED),
                                   (3, 2, PAG_COMMIT | RW, ERROR_CROSSES_OBJECT_BOUNDARY), (3, 0, PAG_COMMIT | RW, ERROR_INVALID_PARAMETER),
                                   (4, 1, PAG_COMMIT | RW, ERROR_INVALID_ADDRESS), (1, 1, 0, ERROR_INVALID_PARAMETER)] {
            assert_eq!(l.dos_set_mem(page(at), cb * PAGE, flag), rc, "page {at}, {cb} pages, {flag:#x}");
        }
        // Read-only, for the program and for calls.
        assert_eq!(l.dos_set_mem(page(1), PAGE, PAG_READ), NO_ERROR);
        assert_eq!(l.arena_fault(page(1), true, false), Some(Violation));
        assert!(l.guest_write::<u32>(page(1), 2).is_none() && l.guest_read::<u32>(page(1)) == Some(1));
        assert_eq!(l.arena_query(page(1), 9 * PAGE), Some((PAGE, PAG_SHARED | PAG_COMMIT | PAG_READ)));
        // A guard goes when it is met.
        assert_eq!(l.dos_set_mem(page(2), PAGE, RW | PAG_GUARD), NO_ERROR);
        assert_eq!(l.arena_query(page(2), PAGE), Some((PAGE, PAG_SHARED | PAG_COMMIT | RW | PAG_GUARD)));
        assert_eq!([l.arena_fault(page(2), true, false), l.arena_fault(page(2), true, false)], [Some(Guard), Some(Retry)]);
        // A new block at the same place starts anew.
        assert_eq!(l.arena_free(a), Some(NO_ERROR));
        assert_eq!(l.arena_alloc(PLACE, None, 4 * PAGE, RW | PAG_COMMIT), Some(NO_ERROR));
        assert_eq!(l.arena_query(a, 9 * PAGE), Some((4 * PAGE, PAG_SHARED | PAG_COMMIT | PAG_BASE | RW)));
        // Held for reading alone, it is not made writable.
        l.shared.with_arena_table(|t, _, _| t.blocks[0].read_only = t.blocks[0].holders.clone()).unwrap();
        assert_eq!(l.dos_set_mem(a, PAGE, RW), ERROR_ACCESS_DENIED);
        l.shared.leave_thread_session();
    }

    /// A block has at most `MAX_HOLDERS` holders: the calls that would add
    /// one answer so.
    #[test]
    fn a_block_has_so_many_holders() {
        let mut t = ArenaTable::default();
        let o = t.alloc(1, PAG_READ, None, 1).unwrap();
        for pid in 2..=MAX_HOLDERS as u32 { t.hold(o, pid).unwrap(); }
        assert_eq!(t.hold_as(o, 0x7777, false).map_err(HoldError::answer), Err(ERROR_NOT_ENOUGH_MEMORY));
        assert_eq!(t.hold_as(o, 5, true).map_err(HoldError::answer), Ok(()), "one that has it");
        assert_eq!(t.hold(o + PAGE, 1).map_err(HoldError::answer), Err(ERROR_INVALID_ADDRESS));
    }

    /// Runs of committed pages: joined where they touch, bounded.
    #[test]
    fn committed_pages_are_runs() {
        let mut t = ArenaTable::default();
        t.alloc(2000 * PAGE, PAG_READ, None, 1).unwrap();
        let b = &mut t.blocks[0];
        assert!(b.commit(4, 2) && b.commit(8, 1) && b.commit(0, 1));
        assert_eq!(b.committed, [(0, 1), (4, 2), (8, 1)]);
        assert_eq!([b.committed_in(0, 9), b.committed_in(5, 3), b.committed_in(1, 3)], [4, 1, 0]);
        assert!(b.commit(6, 2));
        assert_eq!(b.committed, [(0, 1), (4, 5)]);
        for i in 0..MAX_COMMIT_RUNS as u32 - 2 { assert!(b.commit(20 + 2 * i, 1)); }
        let full = b.committed.clone();
        assert!(!b.commit(1900, 1), "too many runs");
        assert_eq!(b.committed, full);
        assert!(b.commit(1, 3), "one that joins two");
    }

    /// A fault never maps a block let go meanwhile (security audit
    /// 2026-11-25, H1): one thread faults on a block over and over while
    /// another allocates and frees it; right after each free, before it is
    /// allocated again, its page must not be present.
    #[test]
    fn a_fault_never_maps_a_block_let_go() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let d = tempfile::tempdir().unwrap();
        let l = loader_in_session(d.path());
        l.shared.process_tables_ready.store(true, Ordering::Release);
        let pte = process_pte_at(SHARED_ARENA_BASE).unwrap();
        let done = AtomicBool::new(false);
        /// Stops the faulting thread also when an assertion fails.
        struct Stop<'a>(&'a AtomicBool);
        impl Drop for Stop<'_> { fn drop(&mut self) { self.0.store(true, Ordering::Relaxed); } }
        std::thread::scope(|s| {
            s.spawn(|| while !done.load(Ordering::Relaxed) {
                let _ = l.arena_fault(SHARED_ARENA_BASE, true, false);
            });
            let _stop = Stop(&done);
            for i in 0..300 {
                assert_eq!(l.arena_alloc(PLACE, None, 0x1000, PAG_COMMIT | PAG_READ | PAG_WRITE), Some(NO_ERROR));
                assert_eq!(l.guest_read::<u32>(PLACE), Some(SHARED_ARENA_BASE), "the lowest block");
                std::thread::yield_now();
                assert_eq!(l.arena_free(SHARED_ARENA_BASE), Some(NO_ERROR));
                let e = l.system_read::<u64>(pte).unwrap();
                assert_eq!(e & 1, 0, "iteration {i}: a block let go stays unmapped");
            }
        });
        l.shared.leave_thread_session();
    }

    /// A free whose TLB shootdown times out (review of c390ac8f, V4):
    /// the call fails, the block stays this process's in the table, and
    /// its page is put back in the process tables as it was, so that both
    /// agree; once the vCPU answers, the free goes through.
    #[test]
    fn a_free_that_cannot_shoot_down_keeps_the_page_mapped() {
        use std::sync::atomic::Ordering;
        let d = tempfile::tempdir().unwrap();
        let l = loader_in_session(d.path());
        l.shared.process_tables_ready.store(true, Ordering::Release);
        let pte = process_pte_at(SHARED_ARENA_BASE).unwrap();
        assert_eq!(l.arena_alloc(PLACE, None, 0x1000, PAG_COMMIT | PAG_READ | PAG_WRITE), Some(NO_ERROR));
        assert_eq!(l.guest_read::<u32>(PLACE), Some(SHARED_ARENA_BASE));
        assert!(matches!(l.arena_fault(SHARED_ARENA_BASE, true, false), Some(super::super::vmem::FaultKind::Retry)), "mapped by a fault");
        let mapped = l.system_read::<u64>(pte).unwrap();
        assert_eq!(mapped & 1, 1, "present");
        let stuck = l.shared.tlb.register();
        let old = l.shared.tlb.enter(&stuck);
        super::super::vmem::TlbSync::clean(&stuck, old);
        assert_ne!(l.arena_free(SHARED_ARENA_BASE), Some(NO_ERROR), "a vCPU may still reach it: not freed");
        assert_eq!(l.system_read::<u64>(pte), Some(mapped), "the page as it was");
        assert!(l.shared.guest_mem.arena_allows(SHARED_ARENA_BASE, 4, true), "still held");
        super::super::vmem::TlbSync::leave(&stuck);
        assert_eq!(l.arena_free(SHARED_ARENA_BASE), Some(NO_ERROR));
        assert_eq!(l.system_read::<u64>(pte).unwrap() & 1, 0, "let go: unmapped");
        l.shared.leave_thread_session();
    }

    /// Reaping a child sweeps the table at once (ADR-0049 addendum): a
    /// block only a dead process held is gone from the file, without
    /// waiting for the next call on the table; a live holder stays.
    #[test]
    fn reaping_a_child_sweeps_the_table_at_once() {
        let d = tempfile::tempdir().unwrap();
        let l = loader_in_session(d.path());
        let me = l.shared.process_id();
        let path = d.path().join("s").join(SHARED_MEM_TABLE);
        let mut t = ArenaTable { arena: Some(l.shared.arena.get().unwrap().id()), blocks: Vec::new() };
        let dead = t.alloc(1, PAG_READ, Some("\\SHAREMEM\\DEAD".into()), 0x7777).unwrap();
        let shared = t.alloc(1, PAG_READ, None, 0x7777).unwrap();
        t.hold(shared, me).unwrap();
        std::fs::write(&path, t.encode()).unwrap();
        l.shared.sweep_after_child();
        let t = ArenaTable::parse(&std::fs::read(&path).unwrap());
        assert!(t.at(dead).is_none() && t.by_name("\\SHAREMEM\\DEAD").is_none(), "the dead process's block is gone");
        assert_eq!(t.at(shared).map(|b| b.holders.clone()), Some(vec![me]), "the live holder keeps its block");
        l.shared.leave_thread_session();
    }

    /// A child DosKillProcess ended is swept as soon as its host process
    /// is gone, even when the parent never waits for it (ADR-0049
    /// addendum): the watcher ends a child that outlives the grace and
    /// sweeps the table.
    #[test]
    fn a_killed_child_is_swept_without_being_waited_for() {
        let d = tempfile::tempdir().unwrap();
        let l = loader_in_session(d.path());
        let path = d.path().join("s").join(SHARED_MEM_TABLE);
        let mut t = ArenaTable { arena: Some(l.shared.arena.get().unwrap().id()), blocks: Vec::new() };
        let dead = t.alloc(1, PAG_READ, Some("\\SHAREMEM\\KILLED".into()), 0x7777).unwrap();
        std::fs::write(&path, t.encode()).unwrap();
        // A host child that ignores nothing but outlives a short grace.
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let handle = super::super::host_signal::ProcessHandle::open(child.id()).expect("pidfd_open");
        super::super::signals::watch_killed_child(&l.shared, &handle, 0x7777, std::time::Duration::from_millis(50));
        let t = ArenaTable::parse(&std::fs::read(&path).unwrap());
        assert!(t.at(dead).is_none(), "the killed child's block is gone before anyone waits for it");
        assert!(child.try_wait().unwrap().is_some(), "its host process was ended");
        l.shared.leave_thread_session();
    }

    /// A tile-aligned block starts a 64 KB tile, past blocks that do not;
    /// the space before it stays free for page-aligned ones.
    #[test]
    fn tile_aligned_blocks_start_a_tile() {
        let mut t = ArenaTable { arena: Some((1, 1)), blocks: Vec::new() };
        let a = t.alloc(PAGE, PAG_READ, None, 1).unwrap();
        assert_eq!(a, 0);
        let b = t.alloc_aligned(PAGE, PAG_READ, None, 1, TILE_SIZE).unwrap();
        assert_eq!(b, TILE_SIZE, "past the first block, at the next tile");
        assert_eq!(t.alloc(PAGE, PAG_READ, None, 1), Some(PAGE), "the gap is still used");
        assert_eq!(t.alloc_aligned(SHARED_ARENA_SIZE, PAG_READ, None, 1, TILE_SIZE), None, "no room");
    }

    #[test]
    fn a_table_of_another_arena_is_not_shared() {
        let d = tempfile::tempdir().unwrap();
        let l = loader_in_session(d.path());
        // A live process (this one, by its OS/2 id) holds a block of another arena.
        let mut other = ArenaTable { arena: Some((1, 2)), blocks: Vec::new() };
        other.alloc(1, PAG_READ, None, l.shared.process_id()).unwrap();
        std::fs::write(d.path().join("s").join(SHARED_MEM_TABLE), other.encode()).unwrap();
        assert_eq!(l.arena_alloc(DYNAMIC_ALLOC_BASE, None, 1, PAG_READ), None, "falls back to the process");
        // Once its blocks are gone, the table is taken over.
        let mut dead = ArenaTable { arena: Some((1, 2)), blocks: Vec::new() };
        dead.alloc(1, PAG_READ, None, 4242).unwrap();
        std::fs::write(d.path().join("s").join(SHARED_MEM_TABLE), dead.encode()).unwrap();
        assert_eq!(l.arena_alloc(DYNAMIC_ALLOC_BASE, None, 1, PAG_READ), Some(NO_ERROR));
        l.shared.leave_thread_session();
    }

    #[test]
    fn the_arena_is_shared_memory_mapped_into_guest_memory() {
        let arena = Arena::create().unwrap();
        // Two guests (as two processes would have) see the same pages.
        let a = super::super::guest_mem::GuestMemory::alloc(2 * SHARED_ARENA_SIZE as usize);
        let b = super::super::guest_mem::GuestMemory::alloc(2 * SHARED_ARENA_SIZE as usize);
        a.map_shared(SHARED_ARENA_SIZE, SHARED_ARENA_SIZE as usize, arena.fd()).unwrap();
        b.map_shared(SHARED_ARENA_SIZE, SHARED_ARENA_SIZE as usize, arena.fd()).unwrap();
        a.write::<u32>(SHARED_ARENA_SIZE + 0x2004, 0xC0FFEE).unwrap();
        assert_eq!(b.read::<u32>(SHARED_ARENA_SIZE + 0x2004), Some(0xC0FFEE));
        a.write::<u32>(0x2004, 1).unwrap();
        assert_eq!(b.read::<u32>(0x2004), Some(0), "private pages stay private");
        arena.zero(0x2000, 0x1000);
        assert_eq!(a.read::<u32>(SHARED_ARENA_SIZE + 0x2004), Some(0), "a freed block reads zero");
        // Bounds and alignment are checked.
        assert!(a.map_shared(1, 4096, arena.fd()).is_err());
        assert!(a.map_shared(0, 3 * SHARED_ARENA_SIZE as usize, arena.fd()).is_err());
        assert!(a.map_shared(0, 0, arena.fd()).is_err());
        // The arena cannot be resized.
        let f = std::fs::File::from(arena.fd.try_clone().unwrap());
        assert!(f.set_len(4096).is_err());
        assert!(Arena::from_fd(arena.fd.try_clone().unwrap()).is_ok());
        let plain = OwnedFd::from(tempfile::tempfile().unwrap());
        assert!(Arena::from_fd(plain).is_err(), "an unsealed file is no arena");
    }
}
