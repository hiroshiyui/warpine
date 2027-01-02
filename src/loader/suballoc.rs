// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Memory suballocation: `DosSubSetMem`, `DosSubAllocMem`, `DosSubFreeMem`,
//! `DosSubUnsetMem` (DOSCALLS 344–347).
//!
//! Behaviour from IBM's *Control Program Programming Reference* and
//! `<bsememf.h>` / `<bseerr.h>`:
//! - `DosSubSetMem(pOffset, flags, size)` makes `size` bytes at `pOffset`
//!   a pool: `DOSSUB_INIT` initialises it, `DOSSUB_GROW` makes an existing
//!   pool larger (`ERROR_DOSSUB_SHRINK` for a smaller size; `DOSSUB_INIT`
//!   has no meaning then), `DOSSUB_SPARSE_OBJ` says the pages start
//!   uncommitted (it must match the pool's when growing),
//!   `DOSSUB_SERIALIZE` serialises access; without `DOSSUB_INIT` the call
//!   attaches to a pool set up before. Sizes are rounded down to a multiple
//!   of 8; 64 bytes are control information, so a pool has at least 72;
//! - `DosSubAllocMem(pOffset, &pBlock, size)` returns a block of `size`
//!   bytes rounded up to a multiple of 8, at most the pool size less 64;
//!   `ERROR_DOSSUB_NOMEM` when no free space is large enough;
//! - `DosSubFreeMem(pOffset, pBlock, size)` returns a block (its size
//!   rounded up the same way); `ERROR_DOSSUB_OVERLAP` when it overlaps free
//!   space;
//! - `DosSubUnsetMem(pOffset)` ends the pool (before its memory is freed);
//!   a pool whose memory `DosFreeMem` frees without it ends then
//!   (`forget_range`), so the memory can hold a new pool later.
//!
//! The pool's bookkeeping lives on the host (`SubAllocTable`), never in
//! guest memory: the 64 control bytes stay reserved but unused, and a guest
//! cannot corrupt the allocator. Pool counts and free-list sizes are
//! bounded. A pool with `DOSSUB_SPARSE_OBJ` commits the pages of each block
//! it gives out that are not yet (ADR-0247); none is decommitted when the
//! block is freed. Every call is serialised, so `DOSSUB_SERIALIZE` is only
//! recorded (and checked when growing).
//!
//! Warpine's choices where the documents say nothing:
//! - unknown flag bits, and a `DOSSUB_GROW` whose `DOSSUB_SPARSE_OBJ` or
//!   `DOSSUB_SERIALIZE` differs from the pool's, are `ERROR_DOSSUB_BADFLAG`;
//! - a sparse pool whose pages cannot be committed has no block to give:
//!   `ERROR_DOSSUB_NOMEM`;
//! - a pool smaller than 72 bytes, outside guest memory, at address 0, or
//!   — without `DOSSUB_INIT` — not set up before is
//!   `ERROR_INVALID_PARAMETER`; growing an unknown pool likewise;
//! - a new or grown pool that overlaps another pool is `ERROR_DOSSUB_OVERLAP`;
//! - a block size of 0 is `ERROR_INVALID_PARAMETER`, one above the pool size
//!   less 64 `ERROR_DOSSUB_BADSIZE`;
//! - a pool that was never set up (or was unset) is `ERROR_DOSSUB_CORRUPTED`
//!   for alloc, free and unset (OS/2 would find no control information);
//! - freeing a block outside the pool's usable space or not on an 8-byte
//!   boundary of it is `ERROR_INVALID_PARAMETER`;
//! - free space is handed out first fit, lowest address first;
//! - each attach (`DosSubSetMem` without `DOSSUB_INIT`) needs its own
//!   `DosSubUnsetMem`; the last one ends the pool.
//!
//! **Shared pools** (ADR-0133): a pool in the shared arena is one pool for
//! every process of the session that holds its memory. Its bookkeeping is
//! the session's `suballoc` table (`SUBALLOC_TABLE`, read and written under
//! the shared-memory table's lock, `with_arena_tables`), so `DosSubSetMem`
//! without `DOSSUB_INIT` in another process attaches to it and blocks one
//! process takes the others see taken. Attaches count per process; a
//! process that ends loses its attaches, and the pool ends with its last
//! attach or with the shared block it lies in. A shared pool must lie in
//! one block the caller holds (else `ERROR_INVALID_PARAMETER`); smaller
//! bounds apply (`MAX_SHARED_POOLS`, `MAX_SHARED_FREE_RANGES`,
//! `MAX_SHARED_ATTACHERS`: `ERROR_NOT_ENOUGH_MEMORY`). Every call on a
//! shared pool is serialised across the session, so `DOSSUB_SERIALIZE`
//! changes nothing there either.

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::session_threads::SUBALLOC_TABLE;
pub use super::suballoc_table::*;
use log::debug;

/// Arena blocks `freed` (offsets and sizes from the arena's start) are
/// gone: the shared pools in them end (under the shared-memory table's
/// lock, `with_arena_tables`).
pub(crate) fn forget_shared_pools(t: &super::session_threads::SessionTables, freed: &[(u32, u32)]) -> std::io::Result<()> {
    let Some(bytes) = t.read(SUBALLOC_TABLE, MAX_SHARED_TABLE_BYTES)? else { return Ok(()) };
    let mut table = SubAllocTable::parse(&bytes, SHARED_ARENA_BASE, SHARED_ARENA_BASE + SHARED_ARENA_SIZE)
        .unwrap_or_else(SubAllocTable::shared);
    let before = table.clone();
    for &(offset, size) in freed {
        table.forget_range(SHARED_ARENA_BASE + offset, size);
    }
    if table != before { t.write(SUBALLOC_TABLE, table.encode().as_bytes())?; }
    Ok(())
}

impl super::SharedState {
    /// Run `f` on the session's shared pools (process `me`), after dropping
    /// ended processes' attaches and pools whose block is gone; written
    /// back when changed. `f` also gets whether `[base, base + size)` lies
    /// in one block `me` holds. `None`: no session table (no shared pool).
    fn with_shared_pools<R>(&self, f: impl FnOnce(&mut SubAllocTable, u32, &dyn Fn(u32, u32) -> bool) -> R) -> Option<R> {
        let me = self.process_id();
        self.with_arena_tables(|arena, live, _, t| -> std::io::Result<R> {
            let (lo, hi) = (SHARED_ARENA_BASE, SHARED_ARENA_BASE + SHARED_ARENA_SIZE);
            let bytes = t.read(SUBALLOC_TABLE, MAX_SHARED_TABLE_BYTES)?.unwrap_or_default();
            let mut table = SubAllocTable::parse(&bytes, lo, hi).unwrap_or_else(|| {
                if !bytes.is_empty() { log::warn!("shared suballocation table malformed: its pools are gone"); }
                SubAllocTable::shared()
            });
            let original = table.clone();
            let in_block = |base: u32, size: u32, who: Option<u32>| -> bool {
                let Some(off) = base.checked_sub(lo) else { return false };
                arena.containing(off).is_some_and(|b| {
                    off.checked_add(size).is_some_and(|e| e <= b.offset + b.size)
                        && who.is_none_or(|p| b.holders.contains(&p))
                })
            };
            table.sweep(live, |b, s| in_block(b, s, None));
            let r = f(&mut table, me, &|b, s| in_block(b, s, Some(me)));
            if table != original || bytes.is_empty() {
                t.write(SUBALLOC_TABLE, table.encode().as_bytes())?;
            }
            Ok(r)
        }).ok()?.inspect_err(|e| log::warn!("shared suballocation table: {e}")).ok()
    }
}

/// `ERROR_DOSSUB_CORRUPTED`, as for no pool, when the one at `base` lies in
/// memory the process does not hold: another program's blocks are not taken
/// or given back by who only guesses where its pool is.
fn check_held(t: &SubAllocTable, base: u32, usable: &dyn Fn(u32, u32) -> bool) -> Result<(), u32> {
    match t.pool_size(base) {
        Some(size) if !usable(base, size) => Err(ERROR_DOSSUB_CORRUPTED),
        _ => Ok(()),
    }
}

impl super::Loader {
    /// The end of the guest memory a pool at `base` lies in (a WE
    /// process's high-memory pool's too, ADR-0187).
    fn guest_mem_limit(&self, base: u32) -> u32 {
        self.shared.guest_mem.region_end(base).unwrap_or_else(|| u32::try_from(self.shared.guest_mem.size()).unwrap_or(u32::MAX))
    }

    /// Run `f` on the table that keeps the pool at `base`: the session's
    /// shared one for a pool in the shared arena, else the process's own.
    /// `f` gets the table, the process id and whether a pool's memory is
    /// one the process may use there. `lost` when the shared table could
    /// not be written: what `f` did is not kept.
    fn with_pools<R>(&self, base: u32, lost: R, f: impl FnOnce(&mut SubAllocTable, u32, &dyn Fn(u32, u32) -> bool) -> R) -> R {
        if super::shared_arena::in_arena(base) {
            let mut f = Some(f);
            if let Some(r) = self.shared.with_shared_pools(|t, me, ok| (f.take().expect("called once"))(t, me, ok)) {
                return r;
            }
            // No session table: the arena is not shared; the process's own.
            let Some(f) = f else { return lost };
            return f(&mut self.shared.suballoc.lock_or_recover(), 0, &|_, _| true);
        }
        f(&mut self.shared.suballoc.lock_or_recover(), 0, &|_, _| true)
    }

    /// DosSubSetMem (ordinal 344).
    pub fn dos_sub_set_mem(&self, base: u32, flags: u32, size: u32) -> u32 {
        // Not a pool in Warpine's own blocks (a TIB, an exception record;
        // ADR-0193 rule 3, code review 2026-12-12).
        if self.shared.mem_mgr.lock_or_recover().in_warpine_block(base) { return ERROR_INVALID_PARAMETER; }
        let limit = self.guest_mem_limit(base);
        let rc = self.with_pools(base, ERROR_DOSSUB_NOMEM, |t, me, usable| {
            // A new or grown shared pool must lie in one block this process holds.
            let rounded = size & !(DOSSUB_GRANULE - 1);
            if flags & (DOSSUB_INIT | DOSSUB_GROW) != 0 && flags & !VALID_FLAGS == 0 && !usable(base, rounded) {
                return ERROR_INVALID_PARAMETER;
            }
            if flags & (DOSSUB_INIT | DOSSUB_GROW) == 0 && t.pool_size(base).is_some_and(|size| !usable(base, size)) {
                return ERROR_INVALID_PARAMETER;
            }
            t.set(me, base, flags, size, limit)
        });
        debug!("  DosSubSetMem({:#x}, flags={:#x}, size={}) -> {}", base, flags, size, rc);
        rc
    }

    /// DosSubAllocMem (ordinal 345).
    pub fn dos_sub_alloc_mem(&self, base: u32, pp_block: u32, size: u32) -> u32 {
        // The result must be writable before a block is taken.
        if !self.guest_output_ok(pp_block, 4) {
            return ERROR_INVALID_PARAMETER;
        }
        match self.with_pools(base, Err(ERROR_DOSSUB_NOMEM), |t, _, usable| {
            check_held(t, base, usable)?;
            t.alloc(base, size).map(|block| (block, t.is_sparse(base)))
        }) {
            Ok((block, sparse)) => {
                if sparse && !self.commit_missing(block, size) {
                    self.dos_sub_free_mem(base, block, size);
                    return ERROR_DOSSUB_NOMEM;
                }
                self.write_out::<u32>(pp_block, block);
                NO_ERROR
            }
            Err(e) => e,
        }
    }

    /// DosSubFreeMem (ordinal 346).
    pub fn dos_sub_free_mem(&self, base: u32, block: u32, size: u32) -> u32 {
        self.with_pools(base, ERROR_DOSSUB_CORRUPTED, |t, _, usable| check_held(t, base, usable).map_or_else(|e| e, |()| t.free(base, block, size)))
    }

    /// DosSubUnsetMem (ordinal 347).
    pub fn dos_sub_unset_mem(&self, base: u32) -> u32 {
        self.with_pools(base, ERROR_DOSSUB_CORRUPTED, |t, me, _| t.unset(me, base))
    }
}

/// Where a pool of the reservation area lies in its own table (ADR-0213
/// stage 3b). The table's addresses are 32 bits and a pool's size a
/// `ULONG`, so each pool there is a table of its own holding one pool at
/// this address, kept under its 64-bit base: a block is its offset from
/// here, added to the base.
const AREA_POOL_AT: u32 = 0x1_0000;

impl super::Loader {
    /// Whether `size` bytes at offset `off` of the area lie in memory a
    /// block of the program's holds (reserved or committed, as a sparse
    /// pool's).
    fn area_holds(&self, off: u64, size: u32) -> bool {
        let Some(end) = off.checked_add(u64::from(size)) else { return false };
        let mut at = off;
        while at < end {
            let (run, flags) = self.ext_query_mem_32(at, u32::try_from(end - at).unwrap_or(u32::MAX));
            if flags & PAG_FREE != 0 || run == 0 { return false; }
            at = (at & !u64::from(PAGE_SIZE - 1)) + u64::from(run);
        }
        true
    }

    /// DosSubSetMem on a pool at `base` in the reservation area: as below
    /// 4 GB, the pool's memory a block's of the program's and no other
    /// pool's. The process's own (the area is no shared memory).
    pub(crate) fn area_sub_set_mem(&self, base: u64, flags: u32, size: u32) -> u32 {
        let Some(off) = self.ext_offset(base) else { return ERROR_INVALID_PARAMETER };
        let mut pools = self.shared.suballoc_area.lock_or_recover();
        let mut table = pools.get(&base).cloned().unwrap_or_default();
        let before = table.pool_size(AREA_POOL_AT);
        let rc = table.set(0, AREA_POOL_AT, flags, size, u32::MAX);
        if rc != NO_ERROR { return rc; }
        let now = table.pool_size(AREA_POOL_AT).unwrap_or(0);
        if before.is_none_or(|b| now > b) {
            if !self.area_holds(off, now) { return ERROR_INVALID_PARAMETER; }
            let end = base.saturating_add(u64::from(now));
            let other = |(&b, t): (&u64, &SubAllocTable)| b != base && b < end && base < b.saturating_add(u64::from(t.pool_size(AREA_POOL_AT).unwrap_or(0)));
            if pools.iter().any(other) { return ERROR_DOSSUB_OVERLAP; }
            if before.is_none() && pools.len() >= MAX_SUBALLOC_POOLS { return ERROR_NOT_ENOUGH_MEMORY; }
        }
        pools.insert(base, table);
        debug!("  DosSubSetMem({base:#x} in the area, flags={flags:#x}, size={size})");
        NO_ERROR
    }

    /// DosSubAllocMem from the area's pool at `base`: the block's address
    /// whole into the 8-byte place `pp_block`, which must be writable
    /// before a block is taken.
    pub(crate) fn area_sub_alloc_mem(&self, base: u64, pp_block: GuestPtr, size: u32) -> u32 {
        if !self.output_ok_at(pp_block, 8) { return ERROR_INVALID_PARAMETER; }
        let mut pools = self.shared.suballoc_area.lock_or_recover();
        let Some(table) = pools.get_mut(&base) else { return ERROR_DOSSUB_CORRUPTED };
        match table.alloc(AREA_POOL_AT, size) {
            Ok(block) => {
                let address = base + u64::from(block - AREA_POOL_AT);
                let committed = !table.is_sparse(AREA_POOL_AT) || self.ext_offset(address).is_some_and(|off| {
                    super::vmem::commit_missing(off, size, |at, n| self.ext_query_mem_32(at, n),
                                                |at, n| self.ext_set_mem(at, u64::from(n), PAG_COMMIT | PAG_DEFAULT))
                });
                if !committed {
                    table.free(AREA_POOL_AT, block, size);
                    return ERROR_DOSSUB_NOMEM;
                }
                if self.write_at::<u64>(pp_block, address).is_none() {
                    // The place went meanwhile: the block is not taken.
                    table.free(AREA_POOL_AT, block, size);
                    return ERROR_INVALID_PARAMETER;
                }
                NO_ERROR
            }
            Err(e) => e,
        }
    }

    /// DosSubFreeMem of `block` in the area's pool at `base`.
    pub(crate) fn area_sub_free_mem(&self, base: u64, block: u64, size: u32) -> u32 {
        let mut pools = self.shared.suballoc_area.lock_or_recover();
        let Some(table) = pools.get_mut(&base) else { return ERROR_DOSSUB_CORRUPTED };
        // A block outside the pool is none of its.
        let Some(block) = block.checked_sub(base).and_then(|at| u32::try_from(at).ok()).and_then(|at| AREA_POOL_AT.checked_add(at)) else {
            return ERROR_INVALID_PARAMETER;
        };
        table.free(AREA_POOL_AT, block, size)
    }

    /// DosSubUnsetMem of the area's pool at `base`: gone with its last attach.
    pub(crate) fn area_sub_unset_mem(&self, base: u64) -> u32 {
        let mut pools = self.shared.suballoc_area.lock_or_recover();
        let Some(table) = pools.get_mut(&base) else { return ERROR_DOSSUB_CORRUPTED };
        let rc = table.unset(0, AREA_POOL_AT);
        if table.pool_size(AREA_POOL_AT).is_none() { pools.remove(&base); }
        rc
    }

    /// The area's pools whose memory a `DosFreeMem` freed end, as below
    /// 4 GB (`forget_range`), so the memory can hold a new pool later.
    pub(crate) fn forget_area_pools(&self) {
        let mut pools = self.shared.suballoc_area.lock_or_recover();
        // Whole: a pool over two blocks ends when either is freed.
        pools.retain(|&base, table| self.ext_offset(base).is_some_and(|off| self.area_holds(off, table.pool_size(AREA_POOL_AT).unwrap_or(0).max(1))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const BASE: u32 = 0x0200_0000;
    const MEM: u32 = 0x1000_0000;

    fn pool(size: u32) -> SubAllocTable {
        let mut t = SubAllocTable::default();
        assert_eq!(t.set(0, BASE, DOSSUB_INIT, size, MEM), NO_ERROR);
        t
    }

    #[test]
    fn set_checks_flags_size_and_range() {
        let mut t = SubAllocTable::default();
        assert_eq!(t.set(0, BASE, DOSSUB_INIT | 0x10, 4096, MEM), ERROR_DOSSUB_BADFLAG);
        assert_eq!(t.set(0, BASE, DOSSUB_INIT, DOSSUB_MIN_POOL - 1, MEM), ERROR_INVALID_PARAMETER);
        assert_eq!(t.set(0, 0, DOSSUB_INIT, 4096, MEM), ERROR_INVALID_PARAMETER);
        assert_eq!(t.set(0, MEM - 64, DOSSUB_INIT, 4096, MEM), ERROR_INVALID_PARAMETER);
        assert_eq!(t.set(0, u32::MAX - 8, DOSSUB_INIT, 4096, u32::MAX), ERROR_INVALID_PARAMETER);
        assert_eq!(t.set(0, BASE, 0, 4096, MEM), ERROR_INVALID_PARAMETER, "attach to nothing");
        assert_eq!(t.set(0, BASE, DOSSUB_GROW, 8192, MEM), ERROR_INVALID_PARAMETER, "grow nothing");
        // 79 rounds down to 72, the smallest pool: one 8-byte block.
        assert_eq!(t.set(0, BASE, DOSSUB_INIT | DOSSUB_SERIALIZE, 79, MEM), NO_ERROR);
        assert_eq!(t.free_bytes(BASE), Some(8));
        assert_eq!(t.set(0, BASE + 64, DOSSUB_INIT, 4096, MEM), ERROR_DOSSUB_OVERLAP);
    }

    /// ADR-0247: a sparse pool commits the pages of the blocks it gives
    /// out, and no others; one whose pages cannot be had gives none.
    #[test]
    fn a_sparse_pool_commits_what_it_gives_out() {
        const PLACE: u32 = 0x9000;
        let l = crate::loader::Loader::new_mock();
        assert_eq!(l.dos_alloc_mem(PLACE, 0x8000, PAG_READ | PAG_WRITE), NO_ERROR);
        let p = l.guest_read::<u32>(PLACE).unwrap();
        let committed = |l: &crate::loader::Loader| l.shared.vmem.lock_or_recover().committed_pages(p).unwrap();
        assert_eq!(l.dos_sub_set_mem(p, DOSSUB_INIT | DOSSUB_SPARSE_OBJ, 0x9000), NO_ERROR);
        assert_eq!(committed(&l), 0);
        assert_eq!(l.dos_sub_alloc_mem(p, PLACE, 100), NO_ERROR);
        assert_eq!(l.dos_sub_alloc_mem(p, PLACE, 100), NO_ERROR, "in a page committed already");
        assert_eq!(committed(&l), 1);
        assert_eq!(l.dos_sub_alloc_mem(p, PLACE, 0x2000), NO_ERROR);
        assert_eq!(committed(&l), 3);
        // The pool is longer than its memory.
        assert_eq!(l.dos_sub_alloc_mem(p, PLACE, 0x6000), ERROR_DOSSUB_NOMEM);
        let free = l.shared.suballoc.lock_or_recover().free_bytes(p);
        assert_eq!(free, Some(0x9000 - DOSSUB_CONTROL_SIZE - 2 * 104 - 0x2000), "the block given back");
        assert_eq!(l.dos_sub_set_mem(p, DOSSUB_GROW | DOSSUB_SPARSE_OBJ | DOSSUB_SERIALIZE, 0xA000), ERROR_DOSSUB_BADFLAG);
    }

    /// A shared pool is used by the processes that hold its memory, no
    /// other (full review 2027-01-02).
    #[test]
    fn a_pool_in_memory_not_held_is_no_pool() {
        let t = pool(256);
        assert_eq!(check_held(&t, BASE, &|b, s| (b, s) == (BASE, 256)), Ok(()));
        assert_eq!(check_held(&t, BASE, &|_, _| false), Err(ERROR_DOSSUB_CORRUPTED));
        assert_eq!(check_held(&t, BASE + 8, &|_, _| false), Ok(()), "none there: the call itself says so");
    }

    #[test]
    fn alloc_rounds_to_eight_and_fills_the_pool() {
        let mut t = pool(1024 + DOSSUB_CONTROL_SIZE);
        let a = t.alloc(BASE, 57).unwrap();
        assert_eq!(a, BASE + DOSSUB_CONTROL_SIZE);
        let b = t.alloc(BASE, 1).unwrap();
        assert_eq!(b, a + 64, "57 bytes took 64");
        assert_eq!(t.free_bytes(BASE), Some(1024 - 72));
        assert_eq!(t.alloc(BASE, 0), Err(ERROR_INVALID_PARAMETER));
        assert_eq!(t.alloc(BASE, 1025), Err(ERROR_DOSSUB_BADSIZE));
        assert_eq!(t.alloc(BASE, u32::MAX), Err(ERROR_DOSSUB_BADSIZE));
        assert_eq!(t.alloc(BASE, 1024), Err(ERROR_DOSSUB_NOMEM));
        assert_eq!(t.alloc(BASE, 1024 - 72).unwrap(), b + 8);
        assert_eq!(t.alloc(BASE, 8), Err(ERROR_DOSSUB_NOMEM));
        assert_eq!(t.alloc(BASE + 8, 8), Err(ERROR_DOSSUB_CORRUPTED));
    }

    #[test]
    fn free_merges_and_detects_overlap() {
        let mut t = pool(256 + DOSSUB_CONTROL_SIZE);
        let a = t.alloc(BASE, 64).unwrap();
        let b = t.alloc(BASE, 64).unwrap();
        let c = t.alloc(BASE, 64).unwrap();
        assert_eq!(t.free(BASE, b, 64), NO_ERROR);
        assert_eq!(t.free(BASE, b, 64), ERROR_DOSSUB_OVERLAP, "freed twice");
        assert_eq!(t.free(BASE, b + 8, 8), ERROR_DOSSUB_OVERLAP, "inside free space");
        assert_eq!(t.free(BASE, a, 72), ERROR_DOSSUB_OVERLAP, "runs into free space");
        assert_eq!(t.free(BASE, a + 4, 8), ERROR_INVALID_PARAMETER, "not on 8 bytes");
        assert_eq!(t.free(BASE, BASE, 8), ERROR_INVALID_PARAMETER, "control information");
        assert_eq!(t.free(BASE, c, 0), ERROR_INVALID_PARAMETER);
        assert_eq!(t.free(BASE, c, 257), ERROR_DOSSUB_BADSIZE);
        assert_eq!(t.free(BASE, c + 64, 64), ERROR_DOSSUB_OVERLAP, "the free tail");
        assert_eq!(t.free(BASE, c + 64, 128), ERROR_INVALID_PARAMETER, "past the pool's end");
        assert_eq!(t.free(BASE, a, 64), NO_ERROR);
        assert_eq!(t.free(BASE, c, 64), NO_ERROR);
        // All one range again: the whole usable space can be taken.
        assert_eq!(t.free_bytes(BASE), Some(256));
        assert_eq!(t.alloc(BASE, 256), Ok(a));
        assert_eq!(t.free(BASE + 1, a, 8), ERROR_DOSSUB_CORRUPTED);
    }

    #[test]
    fn grow_adds_space_and_checks_flags() {
        let mut t = SubAllocTable::default();
        assert_eq!(t.set(0, BASE, DOSSUB_INIT | DOSSUB_SPARSE_OBJ, 128 + 64, MEM), NO_ERROR);
        let a = t.alloc(BASE, 128).unwrap();
        assert_eq!(t.alloc(BASE, 8), Err(ERROR_DOSSUB_NOMEM));
        assert_eq!(t.set(0, BASE, DOSSUB_GROW, 4096, MEM), ERROR_DOSSUB_BADFLAG, "sparse differs");
        assert_eq!(t.set(0, BASE, DOSSUB_GROW | DOSSUB_SPARSE_OBJ, 64, MEM), ERROR_DOSSUB_SHRINK);
        assert_eq!(t.set(0, BASE, DOSSUB_GROW | DOSSUB_SPARSE_OBJ, MEM, MEM), ERROR_INVALID_PARAMETER);
        assert_eq!(t.set(0, BASE, DOSSUB_GROW | DOSSUB_SPARSE_OBJ | DOSSUB_INIT, 256 + 64, MEM), NO_ERROR);
        assert_eq!(t.alloc(BASE, 128), Ok(a + 128));
        assert_eq!(t.alloc(BASE, 8), Err(ERROR_DOSSUB_NOMEM));
        assert_eq!(t.alloc(BASE, 256 + 8), Err(ERROR_DOSSUB_BADSIZE));
        assert_eq!(t.free(BASE, a, 256), NO_ERROR, "freed across the old end");
        assert_eq!(t.free_bytes(BASE), Some(256));
        // Growing into another pool overlaps it.
        assert_eq!(t.set(0, BASE + 4096, DOSSUB_INIT, 4096, MEM), NO_ERROR);
        assert_eq!(t.set(0, BASE, DOSSUB_GROW | DOSSUB_SPARSE_OBJ, 8192, MEM), ERROR_DOSSUB_OVERLAP);
    }

    #[test]
    fn attach_and_unset_count() {
        let mut t = pool(4096);
        assert_eq!(t.set(0, BASE, 0, 4096, MEM), NO_ERROR, "attach");
        assert_eq!(t.unset(0, BASE), NO_ERROR);
        assert!(t.alloc(BASE, 8).is_ok(), "still set");
        assert_eq!(t.unset(0, BASE), NO_ERROR);
        assert_eq!(t.unset(0, BASE), ERROR_DOSSUB_CORRUPTED);
        assert_eq!(t.alloc(BASE, 8), Err(ERROR_DOSSUB_CORRUPTED));
        assert_eq!(t.set(0, BASE, DOSSUB_INIT, 4096, MEM), NO_ERROR, "set up again");
    }

    #[test]
    fn pools_and_free_ranges_are_bounded() {
        let mut t = SubAllocTable::default();
        for i in 0..MAX_SUBALLOC_POOLS as u32 {
            assert_eq!(t.set(0, BASE + i * 128, DOSSUB_INIT, 128, MEM), NO_ERROR);
        }
        assert_eq!(t.set(0, BASE + 0x100_0000, DOSSUB_INIT, 128, MEM), ERROR_NOT_ENOUGH_MEMORY);

        // Fragment a pool: free every other 8-byte block.
        let n = MAX_FREE_RANGES as u32 + 2;
        let size = 2 * 8 * n + DOSSUB_CONTROL_SIZE;
        let mut t = SubAllocTable::default();
        assert_eq!(t.set(0, BASE, DOSSUB_INIT, size, MEM), NO_ERROR);
        let first = t.alloc(BASE, size - DOSSUB_CONTROL_SIZE).unwrap();
        let mut last = NO_ERROR;
        for i in 0..n {
            last = t.free(BASE, first + i * 16, 8);
            if last != NO_ERROR { break; }
        }
        assert_eq!(last, ERROR_NOT_ENOUGH_MEMORY);
        // A free that joins a range still works at the limit.
        assert_eq!(t.free(BASE, first + 8, 8), NO_ERROR);
    }

    #[test]
    fn loader_calls_check_the_result_pointer() {
        let loader = super::super::Loader::new_mock();
        let base = loader.shared.mem_mgr.lock_or_recover().alloc(8192).unwrap();
        assert_eq!(loader.dos_sub_set_mem(base, DOSSUB_INIT, 8192), NO_ERROR);
        assert_eq!(loader.dos_sub_alloc_mem(base, 0, 16), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.dos_sub_alloc_mem(base, u32::MAX - 1, 16), ERROR_INVALID_PARAMETER);
        let out = base + 8192 - 4; // inside the pool's last bytes: fine for the test
        assert_eq!(loader.dos_sub_alloc_mem(base, out, 16), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(out), Some(base + DOSSUB_CONTROL_SIZE));
        assert_eq!(loader.dos_sub_free_mem(base, base + DOSSUB_CONTROL_SIZE, 16), NO_ERROR);
        assert_eq!(loader.dos_sub_unset_mem(base), NO_ERROR);
        assert_eq!(loader.dos_sub_set_mem(base, DOSSUB_INIT, 0x1000_0000), ERROR_INVALID_PARAMETER);
    }

    #[test]
    fn forget_range_ends_overlapping_pools_only() {
        let mut t = pool(4096);
        assert_eq!(t.set(0, BASE, 0, 4096, MEM), NO_ERROR, "attached twice");
        assert_eq!(t.set(0, BASE + 8192, DOSSUB_INIT, 4096, MEM), NO_ERROR);
        assert_eq!(t.forget_range(BASE + 4096, 4096), 0, "between the pools");
        assert_eq!(t.forget_range(BASE, 4096), 1);
        assert_eq!(t.free_bytes(BASE), None, "gone whatever its attach count");
        assert!(t.free_bytes(BASE + 8192).is_some());
        assert_eq!(t.forget_range(BASE + 8192 + 4000, 8), 1, "any overlap ends it");
        assert_eq!(t.forget_range(u32::MAX - 4, 100), 0, "no overflow");
    }

    #[test]
    fn free_mem_without_unset_ends_the_pool() {
        let loader = super::super::Loader::new_mock();
        const PPB: u32 = 0x0000_1000;
        assert_eq!(loader.dos_alloc_mem(PPB, 8192, PAG_COMMIT | PAG_READ | PAG_WRITE), NO_ERROR);
        let base = loader.guest_read::<u32>(PPB).unwrap();
        assert_eq!(loader.dos_sub_set_mem(base, DOSSUB_INIT, 8192), NO_ERROR);
        assert_eq!(loader.dos_sub_set_mem(base, DOSSUB_INIT, 8192), ERROR_DOSSUB_OVERLAP);
        // Freed without DosSubUnsetMem.
        assert_eq!(loader.dos_free_mem(base), NO_ERROR);
        assert_eq!(loader.dos_sub_alloc_mem(base, PPB, 16), ERROR_DOSSUB_CORRUPTED);
        // The same memory again: a new pool can be set up there.
        assert_eq!(loader.dos_alloc_mem(PPB, 8192, PAG_COMMIT | PAG_READ | PAG_WRITE), NO_ERROR);
        let again = loader.guest_read::<u32>(PPB).unwrap();
        assert_eq!(again, base, "the freed block is handed out again");
        assert_eq!(loader.dos_sub_set_mem(again, DOSSUB_INIT, 8192), NO_ERROR);
        assert_eq!(loader.dos_sub_unset_mem(again), NO_ERROR);
    }

    const LO: u32 = 0x0E00_0000;
    const HI: u32 = 0x1000_0000;

    /// A shared pool counts attaches per process; one that never attached
    /// cannot unset it; an ended process's attaches go, and the pool with
    /// the last of them or its memory (ADR-0133).
    #[test]
    fn shared_pools_count_attaches_per_process() {
        let mut t = SubAllocTable::shared();
        assert_eq!(t.set(1, LO, DOSSUB_INIT, 4096, HI), NO_ERROR);
        assert_eq!(t.set(2, LO, DOSSUB_SERIALIZE, 0, HI), NO_ERROR);
        assert_eq!(t.set(2, LO, 0, 0, HI), NO_ERROR);
        assert_eq!(t.unset(3, LO), ERROR_DOSSUB_CORRUPTED, "never attached");
        let a = t.alloc(LO, 8).unwrap();
        t.sweep(&HashSet::from([2]), |_, _| true);
        assert_eq!(t.unset(1, LO), ERROR_DOSSUB_CORRUPTED, "process 1 ended");
        assert_eq!(t.unset(2, LO), NO_ERROR);
        assert_eq!(t.alloc(LO, 8).unwrap(), a + 8, "one attach left");
        assert_eq!(t.unset(2, LO), NO_ERROR);
        assert_eq!(t.alloc(LO, 8), Err(ERROR_DOSSUB_CORRUPTED), "the last attach ended it");
        assert_eq!(t.set(1, LO, DOSSUB_INIT, 4096, HI), NO_ERROR);
        t.sweep(&HashSet::from([1]), |_, _| false);
        assert_eq!(t.free_bytes(LO), None, "its memory is gone");
    }

    #[test]
    fn shared_pools_are_bounded() {
        let mut t = SubAllocTable::shared();
        for i in 0..MAX_SHARED_POOLS as u32 {
            assert_eq!(t.set(1, LO + i * 128, DOSSUB_INIT, 128, HI), NO_ERROR);
        }
        assert_eq!(t.set(1, HI - 4096, DOSSUB_INIT, 128, HI), ERROR_NOT_ENOUGH_MEMORY);
        let mut t = SubAllocTable::shared();
        assert_eq!(t.set(0, LO, DOSSUB_INIT, 4096, HI), NO_ERROR);
        for p in 1..MAX_SHARED_ATTACHERS as u32 {
            assert_eq!(t.set(p, LO, 0, 0, HI), NO_ERROR);
        }
        assert_eq!(t.set(9999, LO, 0, 0, HI), ERROR_NOT_ENOUGH_MEMORY);
        assert_eq!(t.set(0, LO, 0, 0, HI), NO_ERROR, "an attacher attaches again");
    }

    #[test]
    fn the_shared_table_round_trips_and_rejects_junk() {
        let mut t = SubAllocTable::shared();
        assert_eq!(t.set(5, LO, DOSSUB_INIT | DOSSUB_SPARSE_OBJ, 4096, HI), NO_ERROR);
        assert_eq!(t.set(6, LO, 0, 0, HI), NO_ERROR);
        let a = t.alloc(LO, 16).unwrap();
        t.alloc(LO, 16).unwrap();
        assert_eq!(t.free(LO, a, 16), NO_ERROR);
        assert_eq!(t.set(5, LO + 8192, DOSSUB_INIT, 72, HI), NO_ERROR);
        t.alloc(LO + 8192, 8).unwrap();
        let text = t.encode();
        assert_eq!(SubAllocTable::parse(text.as_bytes(), LO, HI), Some(t.clone()), "{text}");
        let head = "warpine-suballoc 1\n";
        for junk in [
            "", "warpine-suballoc 2\n", "warpine-suballoc 1\n1 2 3\n",
            &format!("{head}{LO} 64 0 1:1 -\n"),                         // under the smallest pool
            &format!("{head}{} 4096 0 1:1 -\n", LO - 8),                  // below the arena
            &format!("{head}{} 4096 0 1:1 -\n", HI - 8),                  // past it
            &format!("{head}{LO} 4100 0 1:1 -\n"),                       // off the grid
            &format!("{head}{LO} 4096 2 1:1 -\n"),                       // sparse neither 0 nor 1
            &format!("{head}{LO} 4096 0 1:0 -\n"),                       // an attach count of 0
            &format!("{head}{LO} 4096 0 1:1,1:2 -\n"),                   // a process twice
            &format!("{head}{LO} 4096 0 1:1 {}:8\n", LO),                // free space in the control bytes
            &format!("{head}{LO} 4096 0 1:1 {}:8,{}:8\n", LO + 64, LO + 72), // touching ranges
            &format!("{head}{LO} 4096 0 1:1 {}:8\n", LO + 4096),         // free space past the pool
            &format!("{head}{LO} 4096 0 1:1 -\n{} 4096 0 1:1 -\n", LO + 8), // overlapping pools
        ] {
            assert_eq!(SubAllocTable::parse(junk.as_bytes(), LO, HI), None, "{junk:?}");
        }
    }

}
