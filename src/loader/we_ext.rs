// SPDX-License-Identifier: GPL-3.0-or-later
//! WE programs' memory past 4 GB (ADR-0203 addendum 2026-12-18, stage 4's
//! design): a region of guest-physical memory at `WE_EXT_BASE`, mapped at
//! `WE_EXT_WINDOW` by WE's page tables, whose tables lie below 4 GB in the
//! pool's top (`paging::Loader::enable_we_ext`).
//!
//! The region is smaller than 4 GB, so its allocator and page states work
//! in 32-bit offsets from its base, with the types the rest of the memory
//! uses. Only a WE program's `DosAllocMem(OBJ_ANY)` allocates there, once
//! the pool has no room; `DosAllocMem`, `DosFreeMem`, `DosSetMem` and
//! `DosQueryMem` reach it through the call boundary's route of their own
//! (`we_exec.rs`), every other call refusing a pointer there until its
//! handler takes `GuestPhys` (stage 3).

use std::sync::atomic::Ordering;

use super::constants::*;
use super::managers::MemoryManager;
use super::mutex_ext::MutexExt;
use super::paging::process_pte_phys;
use super::vmem::{Change, FaultKind, PageMap};

/// The most zeros written at once when freed memory is handed out again.
const ZERO_CHUNK: usize = 1 << 20;

/// The region's allocator and page states, in offsets from `WE_EXT_BASE`.
pub struct ExtMemory {
    alloc: MemoryManager,
    pages: PageMap,
}

impl Default for ExtMemory {
    fn default() -> Self {
        ExtMemory { alloc: MemoryManager::new(0, WE_EXT_SIZE), pages: PageMap::default() }
    }
}

/// Where offset `off`'s page-table entry lies (below 4 GB, in the pool's
/// top).
fn pte_at(off: u32) -> u32 {
    WE_EXT_TABLES + (off / PAGE_SIZE) * 8
}

/// Offset `off`'s guest-physical address.
fn phys(off: u32) -> u64 {
    WE_EXT_BASE + u64::from(off)
}

/// Offset `off`'s address in the program's window.
fn window(off: u32) -> u64 {
    WE_EXT_WINDOW + u64::from(off)
}

impl super::Loader {
    /// The region's offset a WE program's address `va` names; None outside
    /// its window or when the process has no such memory.
    pub(crate) fn ext_offset(&self, va: u64) -> Option<u32> {
        if !self.shared.we_ext.load(Ordering::Acquire) { return None; }
        u32::try_from(va.checked_sub(WE_EXT_WINDOW)?).ok().filter(|&off| off < WE_EXT_SIZE)
    }

    /// A WE program's address in the region, as its guest-physical one.
    pub(crate) fn ext_phys(&self, va: u64) -> Option<u64> {
        self.ext_offset(va).map(phys)
    }

    /// Write the entries of `changes` (offsets and their access).
    fn apply_ext_changes(&self, changes: &[Change]) {
        for &(off, access) in changes {
            self.system_write::<u64>(pte_at(off), process_pte_phys(phys(off), access));
        }
    }

    /// Zero `len` bytes at offset `off`: what an earlier block left.
    fn zero_ext(&self, off: u32, len: u32) -> bool {
        let zeros = vec![0u8; ZERO_CHUNK];
        (0..len).step_by(ZERO_CHUNK).all(|done| {
            let n = (len - done).min(ZERO_CHUNK as u32) as usize;
            self.guest_write_bytes_phys(phys(off + done), &zeros[..n]).is_some()
        })
    }

    /// `DosAllocMem` in the region past 4 GB (`cb` bytes with `flag`):
    /// the block's address in the window goes to `place`, which false from
    /// frees it again.
    pub(crate) fn ext_alloc_mem(&self, cb: u32, flag: u32, place: impl FnOnce(u64) -> bool) -> u32 {
        if !Self::alloc_mem_args_valid(cb, flag) { return ERROR_INVALID_PARAMETER; }
        if !self.shared.we_ext.load(Ordering::Acquire) { return ERROR_NOT_ENOUGH_MEMORY; }
        let size = cb.div_ceil(PAGE_SIZE) * PAGE_SIZE;
        // The block and its page states in one hold, so a free in between
        // cannot see the one without the other; freed memory zeroed before
        // the block can be reached.
        let changes = {
            let mut ext = self.shared.ext_mem.lock_or_recover();
            let Some((off, stale)) = ext.alloc.alloc_reporting(cb) else { return ERROR_NOT_ENOUGH_MEMORY };
            ext.alloc.take_pending();
            if stale > 0 && !self.zero_ext(off, stale) {
                ext.alloc.free(off);
                return ERROR_NOT_ENOUGH_MEMORY;
            }
            (off, ext.pages.allocate(off, size, flag))
        };
        let (off, changes) = changes;
        self.apply_ext_changes(&changes);
        if !place(window(off)) {
            self.ext_free_mem(off);
            return ERROR_INVALID_PARAMETER;
        }
        log::debug!("  -> allocated past 4 GB at {:#x}", window(off));
        NO_ERROR
    }

    /// `DosFreeMem` of the block at offset `off`.
    pub(crate) fn ext_free_mem(&self, off: u32) -> u32 {
        let changes = {
            let mut ext = self.shared.ext_mem.lock_or_recover();
            let Some(changes) = ext.pages.free(off) else { return ERROR_INVALID_ADDRESS };
            ext.alloc.free(off);
            ext.alloc.take_pending();
            changes
        };
        self.apply_ext_changes(&changes);
        self.flush_tlbs();
        NO_ERROR
    }

    /// `DosSetMem` on `cb` bytes at offset `off` with `flag`: memory no
    /// block holds is `ERROR_INVALID_ADDRESS`.
    pub(crate) fn ext_set_mem(&self, off: u32, cb: u32, flag: u32) -> u32 {
        let outcome = {
            let mut ext = self.shared.ext_mem.lock_or_recover();
            let outcome = match ext.pages.set(off, cb, flag) {
                None => return ERROR_INVALID_ADDRESS,
                Some(Err(e)) => return e,
                Some(Ok(o)) => o,
            };
            // Cleared under the same hold (ADR-0193 rule 1).
            for &page in &outcome.committed {
                if !self.zero_ext(page, PAGE_SIZE) { return ERROR_INVALID_ADDRESS; }
            }
            outcome
        };
        self.apply_ext_changes(&outcome.changes);
        if outcome.downgrade {
            self.flush_tlbs();
        }
        NO_ERROR
    }

    /// `DosQueryMem` at offset `off` for at most `cb` bytes: the run's size
    /// and flags; memory no block holds is free, up to `cb` (whole pages)
    /// or the region's end.
    pub(crate) fn ext_query_mem(&self, off: u32, cb: u32) -> (u32, u32) {
        self.shared.ext_mem.lock_or_recover().pages.query(off, cb).unwrap_or_else(|| {
            let page = off & !(PAGE_SIZE - 1);
            (cb.div_ceil(PAGE_SIZE).saturating_mul(PAGE_SIZE).min(WE_EXT_SIZE - page).max(PAGE_SIZE), PAG_FREE)
        })
    }

    /// A page fault at offset `off` (a write when `write`, a fetch when
    /// `fetch`): what it means, with a guard taken off; None for memory no
    /// block holds.
    pub(crate) fn ext_fault(&self, off: u32, write: bool, fetch: bool) -> Option<FaultKind> {
        let (kind, changes) = self.shared.ext_mem.lock_or_recover().pages.fault(off, write, fetch)?;
        self.apply_ext_changes(&changes);
        Some(kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::paging::pte_access;
    use crate::loader::paging::PageAccess;

    const RW: u32 = PAG_READ | PAG_WRITE;

    fn we_loader() -> crate::loader::Loader {
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        assert!(l.shared.we_ext.load(Ordering::Acquire), "memory past 4 GB with the pool");
        l
    }

    fn entry(l: &crate::loader::Loader, off: u32) -> u64 {
        l.system_read::<u64>(pte_at(off)).unwrap()
    }

    /// The region's window: offsets inside it, nothing before, past its end
    /// or without the region; its tables below 4 GB, protected, out of the
    /// pool's allocatable part.
    #[test]
    fn the_regions_window_names_its_offsets() {
        let l = crate::loader::Loader::new_mock();
        assert_eq!(l.ext_offset(WE_EXT_WINDOW), None, "no region yet");
        let l = we_loader();
        assert_eq!(l.ext_offset(WE_EXT_WINDOW), Some(0));
        assert_eq!(l.ext_offset(WE_EXT_WINDOW + 0x1234_5678), Some(0x1234_5678));
        assert_eq!(l.ext_offset(WE_EXT_WINDOW - 1), None);
        assert_eq!(l.ext_offset(WE_EXT_WINDOW + u64::from(WE_EXT_SIZE)), None, "past its end");
        assert_eq!(l.ext_phys(WE_EXT_WINDOW + 0x2000), Some(WE_EXT_BASE + 0x2000));
        assert_eq!(pte_at(WE_EXT_SIZE - PAGE_SIZE) + 8, WE_POOL_DIRS, "its tables end where the pool's directories start");
        const { assert!(WE_POOL_ALLOC_END <= WE_EXT_DIRS) };
        assert!(crate::loader::guest_mem::protected(WE_EXT_TABLES, 8) && crate::loader::guest_mem::protected(WE_EXT_DIRS, 8));
        assert!(l.guest_write::<u64>(WE_EXT_TABLES, 7).is_none(), "no guest pointer writes them");
        // Its directories lead to its tables.
        assert_eq!(l.system_read::<u64>(WE_EXT_DIRS).unwrap() & !0xFFF, u64::from(WE_EXT_TABLES));
        assert_eq!(l.system_read::<u64>(WE_EXT_DIRS + 8 * 1535).unwrap() & !0xFFF, u64::from(WE_EXT_TABLES + 1535 * PAGE_SIZE));
    }

    /// An allocation there: its pages' entries, committed ones present at
    /// the region's guest-physical addresses, its memory reached past 4 GB,
    /// `DosQueryMem`'s runs, `DosSetMem` committing, a guard page's fault,
    /// a free making every page not present and the block given again
    /// zeroed.
    #[test]
    fn memory_past_4_gb_is_allocated_changed_and_freed() {
        let l = we_loader();
        let mut got = 0u64;
        assert_eq!(l.ext_alloc_mem(0x4000, PAG_COMMIT | RW, |va| { got = va; true }), NO_ERROR);
        assert!(got >= WE_EXT_WINDOW, "{got:#x}");
        let off = l.ext_offset(got).unwrap();
        assert_eq!(entry(&l, off) & !0xFFF & !(1 << 63), phys(off), "the page at its guest-physical address");
        assert_eq!(pte_access(entry(&l, off)), PageAccess::ReadWrite);
        assert!(l.guest_write_phys::<u32>(phys(off + 0x3FFC), 0xC0DE).is_some());
        assert_eq!(l.ext_query_mem(off, 0x10000), (0x4000, PAG_COMMIT | RW | PAG_BASE));
        // Reserved pages, committed by DosSetMem; a guard page.
        let mut res = 0u64;
        assert_eq!(l.ext_alloc_mem(0x3000, RW, |va| { res = va; true }), NO_ERROR);
        let roff = l.ext_offset(res).unwrap();
        assert_eq!(pte_access(entry(&l, roff)), PageAccess::None, "reserved: not present");
        assert_eq!(l.ext_query_mem(roff, 0x1000).1 & PAG_COMMIT, 0);
        assert_eq!(l.ext_set_mem(roff, 0x2000, PAG_COMMIT | RW), NO_ERROR);
        assert_eq!(pte_access(entry(&l, roff + 0x1000)), PageAccess::ReadWrite);
        assert_eq!(l.ext_set_mem(roff + 0x1000, 0x1000, RW | PAG_GUARD), NO_ERROR);
        assert_eq!(l.ext_fault(roff + 0x1000, true, false), Some(FaultKind::Guard));
        assert_eq!(l.ext_fault(roff + 0x1000, true, false), Some(FaultKind::Retry), "its guard taken off");
        assert_eq!(l.ext_fault(roff + 0x2000, true, false), Some(FaultKind::Violation), "a reserved page");
        assert_eq!(l.ext_fault(0x8000_0000, false, false), None, "no block there");
        assert_eq!(l.ext_set_mem(0x8000_0000, 0x1000, PAG_COMMIT | RW), ERROR_INVALID_ADDRESS);
        assert_eq!(l.ext_query_mem(0x8000_0000, 0x3000), (0x3000, PAG_FREE));
        // Freed: not present, once; given again, zeroed.
        assert_eq!(l.ext_free_mem(off), NO_ERROR);
        assert_eq!(l.ext_free_mem(off), ERROR_INVALID_ADDRESS, "freed once");
        assert_eq!(pte_access(entry(&l, off)), PageAccess::None);
        assert_eq!(l.ext_alloc_mem(0x4000, PAG_COMMIT | RW, |va| { got = va; true }), NO_ERROR);
        assert_eq!(l.ext_offset(got), Some(off), "the freed block again");
        assert_eq!(l.guest_read_phys::<u32>(phys(off + 0x3FFC)), Some(0), "zeroed");
        // A place that cannot be written frees the block.
        assert_eq!(l.ext_alloc_mem(0x1000, PAG_COMMIT | RW, |_| false), ERROR_INVALID_PARAMETER);
        assert_eq!(l.ext_alloc_mem(0, PAG_COMMIT | RW, |_| true), ERROR_INVALID_PARAMETER);
        assert_eq!(l.ext_alloc_mem(WE_EXT_SIZE, RW, |_| true), ERROR_NOT_ENOUGH_MEMORY, "more than the region");
    }
}
