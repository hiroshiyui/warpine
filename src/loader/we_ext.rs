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
use super::paging::{is_large_pde, large_pde_for, process_pte_phys, pte_access, pte_frame, table_pde, PageAccess};
use super::vmem::{Change, FaultKind, PageMap};

/// A large page's shift: 2 MB.
const LARGE_SHIFT: u32 = 21;

/// The most zeros written at once when freed memory is handed out again.
const ZERO_CHUNK: usize = 1 << 20;

/// The most bytes `DosRead` / `DosWrite` move at once between a buffer
/// past 4 GB and a handle: a read goes through a scratch block of this
/// size below 4 GB, a write through a host buffer of it.
const IO_CHUNK: u32 = 1 << 20;

/// The region's allocator and page states, in offsets from `WE_EXT_BASE`.
pub struct ExtMemory {
    alloc: MemoryManager,
    pages: PageMap,
}

impl ExtMemory {
    /// Its invariants (ADR-0193 rule 8): the allocator's own, and every
    /// block's page states on an allocated block, within it. A block may
    /// be allocated without page states while `ext_free_mem` gives its
    /// pages back.
    pub fn check_invariants(&self) -> Result<(), String> {
        self.alloc.check_invariants()?;
        for (base, bytes) in self.pages.spans() {
            match self.alloc.block_size(base) {
                Some(size) if bytes <= u64::from(size) => {}
                Some(size) => return Err(format!("page states at {base:#x} (+{bytes:#x}) past their block's {size:#x}")),
                None => return Err(format!("page states at {base:#x} on no allocated block")),
            }
            if u64::from(base) + bytes > u64::from(WE_EXT_SIZE) {
                return Err(format!("page states at {base:#x} (+{bytes:#x}) past the region"));
            }
        }
        Ok(())
    }

    /// [`Self::check_invariants`] after a change, in debug builds: a
    /// failure is a bug of Warpine's, not the program's.
    fn checked(&self, what: &str) {
        if cfg!(debug_assertions) && let Err(e) = self.check_invariants() {
            panic!("{what} left the memory past 4 GB inconsistent: {e}");
        }
    }
}

impl Default for ExtMemory {
    fn default() -> Self {
        ExtMemory { alloc: MemoryManager::new(0, WE_EXT_SIZE), pages: PageMap::default() }
    }
}

/// Where offset `off`'s page-table entry lies: guest-physical, in the
/// slot's tables past the region's memory (ADR-0210), mapped by no guest
/// address.
fn pte_at(off: u32) -> u64 {
    WE_EXT_TABLES + u64::from(off / PAGE_SIZE) * 8
}

/// Where 2 MB `chunk`'s directory entry lies.
fn pde_at(chunk: u32) -> u64 {
    WE_EXT_DIRS + u64::from(chunk) * 8
}

/// Where 2 MB `chunk`'s page table lies.
fn table_at(chunk: u32) -> u64 {
    WE_EXT_TABLES + u64::from(chunk) * u64::from(PAGE_SIZE)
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

    /// The guest-physical address of offset `off`, through its page's
    /// entry (ADR-0210 stage 3: never its base plus the offset, so a page
    /// may lie at any frame), when the page is present, and writable for a
    /// write: a page nobody allocated, a reserved or a guard page is no
    /// memory of the program's.
    fn ext_translate(&self, off: u32, write: bool) -> Option<u64> {
        let entry = self.table_entry(pte_at(off))?;
        let access = pte_access(entry);
        (access.present() && (!write || access.writable()))
            .then(|| pte_frame(entry) + u64::from(off & (PAGE_SIZE - 1)))
    }

    /// `len` bytes at offset `off` as runs of guest-physical memory, page by
    /// page through their entries (adjacent frames joined); None past the
    /// region's end or for a page not reachable (see `ext_translate`).
    fn ext_pieces(&self, off: u32, len: usize, write: bool) -> Option<Vec<(u64, usize)>> {
        let end = u64::from(off).checked_add(len as u64).filter(|&e| e <= u64::from(WE_EXT_SIZE))?;
        let mut pieces: Vec<(u64, usize)> = Vec::new();
        let mut at = u64::from(off);
        if len == 0 { self.ext_translate(off, write)?; }
        while at < end {
            let n = ((at | u64::from(PAGE_SIZE - 1)) + 1).min(end) - at;
            let gpa = self.ext_translate(at as u32, write)?;
            match pieces.last_mut() {
                Some((g, l)) if *g + *l as u64 == gpa => *l += n as usize,
                _ => pieces.push((gpa, n as usize)),
            }
            at += n;
        }
        Some(pieces)
    }

    /// Read `len` bytes at offset `off` of the region: only committed pages
    /// (see `ext_translate`). Translated and copied under the page states'
    /// lock, so no free gives a page back in between.
    pub(crate) fn ext_read_bytes(&self, off: u32, len: usize) -> Option<Vec<u8>> {
        let _held = self.shared.ext_mem.lock_or_recover();
        let mut out = Vec::with_capacity(len);
        for (gpa, n) in self.ext_pieces(off, len, false)? {
            out.extend(self.shared.guest_mem.read_bytes_phys(gpa, n)?);
        }
        Some(out)
    }

    /// Write `data` at offset `off` of the region: only committed, writable
    /// pages, all of them checked before any byte is written (see
    /// [`Self::ext_read_bytes`]).
    #[must_use = "a failed write must fail the call"]
    pub(crate) fn ext_write_bytes(&self, off: u32, data: &[u8]) -> Option<()> {
        let _held = self.shared.ext_mem.lock_or_recover();
        let mut done = 0;
        for (gpa, n) in self.ext_pieces(off, data.len(), true)? {
            self.shared.guest_mem.write_bytes_phys(gpa, &data[done..done + n])?;
            done += n;
        }
        Some(())
    }

    /// One of the region's table or directory entries (Warpine's own read:
    /// no guest address reaches them).
    fn table_entry(&self, at: u64) -> Option<u64> {
        self.shared.guest_mem.read_phys::<u64>(at)
    }

    fn set_table_entry(&self, at: u64, entry: u64) {
        let _ = self.shared.guest_mem.write_phys::<u64>(at, entry);
    }

    /// Write the entries of `changes`, then settle each 2 MB they touch:
    /// not present while it holds no page (its table's memory given back),
    /// one large page where its 512 entries map it whole with the same
    /// rights (ADR-0203 addendum, hardening), its page table otherwise.
    /// True when a translation went (a large page split, or a 2 MB's
    /// table taken out), which every vCPU's TLB must then forget (the
    /// caller flushes). Called with the page states' lock held: a table
    /// given back while another change writes into it would lose that
    /// change's entries.
    #[must_use = "a lost translation must be flushed from the TLBs"]
    fn apply_ext_changes(&self, _held: &ExtMemory, changes: &[Change]) -> bool {
        let mut split = false;
        let mut last = None;
        for &(off, access) in changes {
            self.set_table_entry(pte_at(off), process_pte_phys(phys(off), access));
        }
        for &(off, _) in changes {
            let chunk = off >> LARGE_SHIFT;
            if last == Some(chunk) { continue; }
            last = Some(chunk);
            split |= self.settle_chunk(chunk);
        }
        split
    }

    /// Give 2 MB `chunk` of the region the directory entry its page table
    /// calls for; true when a translation went (see `apply_ext_changes`).
    fn settle_chunk(&self, chunk: u32) -> bool {
        let base = chunk << LARGE_SHIFT;
        let Some(entries) = (0..PAGE_SIZE / 8).map(|i| self.table_entry(pte_at(base + i * PAGE_SIZE))).collect::<Option<Vec<u64>>>()
        else { return false };
        let empty = entries.iter().all(|&e| pte_access(e) == PageAccess::None);
        let want = if empty { 0 } else { large_pde_for(&entries, phys(base)).unwrap_or_else(|| table_pde(table_at(chunk))) };
        let Some(now) = self.table_entry(pde_at(chunk)) else { return false };
        if now == want { return false; }
        self.set_table_entry(pde_at(chunk), want);
        // An empty 2 MB's table: its memory back to the host, read as zero
        // (no entry present) when it is next used.
        if empty && !self.shared.guest_mem.discard_phys(table_at(chunk), PAGE_SIZE as usize) {
            log::debug!("WE memory past 4 GB: chunk {chunk}'s empty table kept");
        }
        (is_large_pde(now) && !is_large_pde(want)) || (now != 0 && want == 0)
    }

    /// Zero `len` bytes at offset `off`: what an earlier block left, or a
    /// page committed now. Warpine's own write, made before the pages'
    /// entries are present, so not through the program's accessors.
    fn zero_ext(&self, off: u32, len: u32) -> bool {
        let zeros = vec![0u8; ZERO_CHUNK];
        (0..len).step_by(ZERO_CHUNK).all(|done| {
            let n = (len - done).min(ZERO_CHUNK as u32) as usize;
            self.shared.guest_mem.write_bytes_phys(phys(off + done), &zeros[..n]).is_some()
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
        // cannot see the one without the other. Freed memory is zero
        // already: `ext_free_mem` gives a block's pages back (or zeroes
        // them) before the allocator may hand it out again.
        let changes = {
            let mut ext = self.shared.ext_mem.lock_or_recover();
            let Some((off, _stale)) = ext.alloc.alloc_reporting(cb) else { return ERROR_NOT_ENOUGH_MEMORY };
            ext.alloc.take_pending();
            let changes = ext.pages.allocate(off, size, flag);
            ext.checked("DosAllocMem");
            // New pages only turn entries present: nothing is lost.
            (off, self.apply_ext_changes(&ext, &changes))
        };
        let (off, lost) = changes;
        if lost { self.flush_tlbs(); }
        if !place(window(off)) {
            self.ext_free_mem(off);
            return ERROR_INVALID_PARAMETER;
        }
        log::debug!("  -> allocated past 4 GB at {:#x}", window(off));
        NO_ERROR
    }

    /// `DosFreeMem` of the block at offset `off`: its pages not present,
    /// every vCPU's TLB flushed, then their host memory given back
    /// (`discard_phys`; zeroed instead where that fails), and only then
    /// the block free for another allocation, which so finds it zero.
    pub(crate) fn ext_free_mem(&self, off: u32) -> u32 {
        let size = {
            let mut ext = self.shared.ext_mem.lock_or_recover();
            let Some(size) = ext.alloc.block_size(off) else { return ERROR_INVALID_ADDRESS };
            // A second free of the block finds no page states: refused.
            let Some(changes) = ext.pages.free(off) else { return ERROR_INVALID_ADDRESS };
            ext.checked("DosFreeMem");
            // Flushed below whether or not a translation went: the pages go.
            let _ = self.apply_ext_changes(&ext, &changes);
            size
        };
        self.flush_tlbs();
        if !self.shared.guest_mem.discard_phys(phys(off), size as usize) && !self.zero_ext(off, size) {
            log::warn!("WE memory past 4 GB at {:#x}: freed but neither given back nor zeroed", window(off));
        }
        let mut ext = self.shared.ext_mem.lock_or_recover();
        ext.alloc.free(off);
        ext.alloc.take_pending();
        ext.checked("DosFreeMem");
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
            ext.checked("DosSetMem");
            let lost = self.apply_ext_changes(&ext, &outcome.changes);
            (outcome.downgrade, lost)
        };
        let (downgrade, lost) = outcome;
        if downgrade || lost {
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

    /// The bytes of a buffer of `len` at offset `off` within the region;
    /// None for one running past its end.
    fn ext_span(&self, off: u32, len: u32) -> Option<u32> {
        off.checked_add(len).filter(|&end| end <= WE_EXT_SIZE).map(|_| len)
    }

    /// A WE program's count place `pcb` (0: none, as for the 32-bit
    /// calls); Err for one Warpine cannot reach.
    fn count_place(&self, pcb: u64) -> Result<Option<u64>, u32> {
        if pcb == 0 { return Ok(None); }
        self.we_read_u32(pcb).map(|_| Some(pcb)).ok_or(ERROR_INVALID_PARAMETER)
    }

    /// How a chunked read or write ends: a failed chunk after others
    /// counts what those moved (the data is in place) as done, else its
    /// error; the count goes to its place.
    fn ext_io_end(&self, rc: u32, done: u32, count_at: Option<u64>) -> u32 {
        let rc = if done > 0 { NO_ERROR } else { rc };
        if rc == NO_ERROR && let Some(at) = count_at && self.we_write_u32(at, done).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        rc
    }

    /// `DosRead(hf, buf, len, pcb)` into a buffer past 4 GB at offset `off`
    /// (ADR-0203 addendum, stage 3's first calls): the handle's read goes
    /// into a scratch block below 4 GB, a chunk at a time, each copied out
    /// at 64 bits; a file is read on while each chunk comes back whole, a
    /// pipe, device or the console gives one chunk, as one read of it
    /// would. `pcb`, the count's place, at 64 bits (0: none).
    pub(crate) fn ext_read(&self, hf: u32, off: u32, len: u32, pcb: u64) -> u32 {
        let Some(len) = self.ext_span(off, len) else { return ERROR_INVALID_PARAMETER };
        let count_at = match self.count_place(pcb) { Ok(at) => at, Err(e) => return e };
        let file = self.handle_target(hf) == Some(super::doscalls::HandleTarget::File);
        let chunk = len.clamp(1, IO_CHUNK);
        // The chunk, and after it the count's place.
        let Some(scratch) = self.alloc_for_warpine(chunk + 4) else { return ERROR_NOT_ENOUGH_MEMORY };
        let count = scratch + chunk;
        let mut done = 0u32;
        let mut rc;
        loop {
            let want = (len - done).min(chunk);
            rc = self.dos_read(hf, scratch, want, count);
            if rc != NO_ERROR { break; }
            let n = self.guest_read::<u32>(count).unwrap_or(0).min(want);
            let copied = self.guest_read_bytes(scratch, n as usize)
                .and_then(|data| self.ext_write_bytes(off + done, &data));
            if copied.is_none() { rc = ERROR_INVALID_PARAMETER; break; }
            done += n;
            if !file || n < want || done == len { break; }
        }
        self.shared.mem_mgr.lock_or_recover().free(scratch);
        self.ext_io_end(rc, done, count_at)
    }

    /// `DosWrite(hf, buf, len, pcb)` from a buffer past 4 GB at offset
    /// `off`: read at 64 bits a chunk at a time and written to the handle
    /// (`write_handle`, as the 32-bit call does), on while each chunk is
    /// taken whole.
    pub(crate) fn ext_write(&self, hf: u32, off: u32, len: u32, pcb: u64) -> u32 {
        let Some(len) = self.ext_span(off, len) else { return ERROR_INVALID_PARAMETER };
        let count_at = match self.count_place(pcb) { Ok(at) => at, Err(e) => return e };
        let mut done = 0u32;
        let mut rc = NO_ERROR;
        loop {
            let want = (len - done).min(IO_CHUNK);
            let Some(data) = self.ext_read_bytes(off + done, want as usize) else { rc = ERROR_INVALID_PARAMETER; break };
            match self.write_handle(hf, &data) {
                Ok(n) => {
                    done += n.min(want);
                    if n < want || done == len { break; }
                }
                Err(e) => { rc = e; break; }
            }
        }
        self.ext_io_end(rc, done, count_at)
    }

    /// A page fault at offset `off` (a write when `write`, a fetch when
    /// `fetch`): what it means, with a guard taken off; None for memory no
    /// block holds.
    pub(crate) fn ext_fault(&self, off: u32, write: bool, fetch: bool) -> Option<FaultKind> {
        let lost = {
            let mut ext = self.shared.ext_mem.lock_or_recover();
            let (kind, changes) = ext.pages.fault(off, write, fetch)?;
            (kind, self.apply_ext_changes(&ext, &changes))
        };
        let (kind, lost) = lost;
        if lost { self.flush_tlbs(); }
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

    fn read_u32(l: &crate::loader::Loader, off: u32) -> Option<u32> {
        l.ext_read_bytes(off, 4).map(|b| u32::from_le_bytes(b[..4].try_into().unwrap()))
    }

    fn write_u32(l: &crate::loader::Loader, off: u32, v: u32) -> Option<()> {
        l.ext_write_bytes(off, &v.to_le_bytes())
    }

    fn entry(l: &crate::loader::Loader, off: u32) -> u64 {
        l.table_entry(pte_at(off)).unwrap()
    }

    /// A committed 2 MB, aligned, is one large page; a guard page or a
    /// change of rights inside it splits it back into its table, a free
    /// too; 4 KB entries stay written below it throughout.
    #[test]
    fn whole_2_mb_runs_are_large_pages() {
        let l = we_loader();
        let pde = |chunk: u32| l.table_entry(pde_at(chunk)).unwrap();
        let mut va = 0u64;
        // 4 MB + 4 KB: whatever its start, at least one aligned 2 MB inside.
        assert_eq!(l.ext_alloc_mem(0x40_1000, PAG_COMMIT | RW, |v| { va = v; true }), NO_ERROR);
        let off = l.ext_offset(va).unwrap();
        let chunk = off.div_ceil(1 << LARGE_SHIFT);
        let mid = chunk << LARGE_SHIFT;
        assert!(is_large_pde(pde(chunk)), "{:#x}", pde(chunk));
        assert_eq!(pde(chunk) & 0x000F_FFFF_FFE0_0000, phys(mid), "maps its own 2 MB");
        assert_eq!(pte_access(entry(&l, mid + 0x1000)), PageAccess::ReadWrite, "4 KB entries kept");
        assert!(write_u32(&l, mid + 0x1000, 7).is_some());
        // A guard page splits it.
        assert_eq!(l.ext_set_mem(mid + 0x1000, 0x1000, RW | PAG_GUARD), NO_ERROR);
        assert_eq!(pde(chunk), table_pde(table_at(chunk)), "back to its table");
        // Taken off by a touch, the run is whole again.
        assert_eq!(l.ext_fault(mid + 0x1000, true, false), Some(FaultKind::Guard));
        assert!(is_large_pde(pde(chunk)), "whole again");
        // Read-only throughout: a read-only large page.
        assert_eq!(l.ext_set_mem(mid, 1 << LARGE_SHIFT, PAG_READ), NO_ERROR);
        assert!(is_large_pde(pde(chunk)) && pde(chunk) & 2 == 0, "read-only: {:#x}", pde(chunk));
        assert_eq!(l.ext_free_mem(off), NO_ERROR);
        assert_eq!(pde(chunk), 0, "freed: no page there, its table taken out");
        assert_eq!(l.table_entry(table_at(chunk)), Some(0), "and its memory given back");
        // A block smaller than 2 MB never is one.
        assert_eq!(l.ext_alloc_mem(0x1F_F000, PAG_COMMIT | RW, |v| { va = v; true }), NO_ERROR);
        let small = l.ext_offset(va).unwrap();
        assert!(!is_large_pde(pde(small >> LARGE_SHIFT)) && !is_large_pde(pde((small + 0x1F_E000) >> LARGE_SHIFT)));
        assert_eq!(l.ext_free_mem(small), NO_ERROR);
    }

    /// Accesses go page by page through the entries (ADR-0210 stage 3): a
    /// page whose entry names another frame is read and written there, a
    /// copy across it split at the page's edge, and a copy into a page not
    /// writable fails whole, nothing written.
    #[test]
    fn accesses_follow_each_pages_entry() {
        let l = we_loader();
        let (mut a, mut b) = (0u64, 0u64);
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | RW, |v| { a = v; true }), NO_ERROR);
        assert_eq!(l.ext_alloc_mem(0x1000, PAG_COMMIT | RW, |v| { b = v; true }), NO_ERROR);
        let (ao, bo) = (l.ext_offset(a).unwrap(), l.ext_offset(b).unwrap());
        // A's second page mapped at B's frame, as frames may place it.
        let second = ao + 0x1000;
        l.set_table_entry(pte_at(second), process_pte_phys(phys(bo), PageAccess::ReadWrite));
        let data: Vec<u8> = (0..16).collect();
        assert!(l.ext_write_bytes(second - 8, &data).is_some(), "across the edge");
        assert_eq!(l.ext_read_bytes(ao + 0xFF8, 8), Some(data[..8].to_vec()), "before the edge, in A's first frame");
        assert_eq!(l.ext_read_bytes(bo, 8), Some(data[8..].to_vec()), "after it, in B's frame");
        assert_eq!(l.ext_read_bytes(second - 8, 16), Some(data.clone()), "read back whole through the entries");
        assert_eq!(l.we_read_bytes(a + 0xFF8, 16), Some(data.clone()), "at the program's own address");
        // A read-only page: the write fails whole.
        l.set_table_entry(pte_at(second), process_pte_phys(phys(bo), PageAccess::Read));
        assert!(l.ext_write_bytes(second - 4, &[0xAA; 8]).is_none());
        assert_eq!(l.ext_read_bytes(ao + 0xFFC, 4), Some(data[4..8].to_vec()), "nothing written before it");
        // No physical address past 4 GB reaches the region.
        assert!(l.guest_read_phys::<u32>(phys(ao)).is_none() && l.guest_write_bytes_phys(phys(ao), &[1]).is_none());
        l.set_table_entry(pte_at(second), process_pte_phys(phys(second), PageAccess::ReadWrite));
        assert_eq!(l.ext_free_mem(ao), NO_ERROR);
        assert_eq!(l.ext_free_mem(bo), NO_ERROR);
    }

    /// A 2 MB's table is in use only while it holds a page: put in with the
    /// first, taken out with the last (ADR-0210, tables on demand).
    #[test]
    fn tables_are_put_in_and_taken_out_with_their_pages() {
        let l = we_loader();
        let (mut a, mut b) = (0u64, 0u64);
        assert_eq!(l.ext_alloc_mem(0x1000, PAG_COMMIT | RW, |v| { a = v; true }), NO_ERROR);
        assert_eq!(l.ext_alloc_mem(0x1000, RW, |v| { b = v; true }), NO_ERROR);
        let (ao, bo) = (l.ext_offset(a).unwrap(), l.ext_offset(b).unwrap());
        assert_eq!(ao >> LARGE_SHIFT, bo >> LARGE_SHIFT, "both in one 2 MB");
        let chunk = ao >> LARGE_SHIFT;
        assert_eq!(l.table_entry(pde_at(chunk)), Some(table_pde(table_at(chunk))), "put in with the committed page");
        // The reserved one alone: no page present, the table taken out.
        assert_eq!(l.ext_free_mem(ao), NO_ERROR);
        assert_eq!(l.table_entry(pde_at(chunk)), Some(0));
        assert!(read_u32(&l, bo).is_none(), "reserved: not reached");
        // Committed by DosSetMem: put in again, the page reached and zero.
        assert_eq!(l.ext_set_mem(bo, 0x1000, PAG_COMMIT | RW), NO_ERROR);
        assert_eq!(l.table_entry(pde_at(chunk)), Some(table_pde(table_at(chunk))));
        assert_eq!(read_u32(&l, bo), Some(0));
        // Decommitted: out again.
        assert_eq!(l.ext_set_mem(bo, 0x1000, PAG_DECOMMIT), NO_ERROR);
        assert_eq!(l.table_entry(pde_at(chunk)), Some(0));
        assert_eq!(l.ext_free_mem(bo), NO_ERROR);
        assert_eq!(l.shared.ext_mem.lock_or_recover().check_invariants(), Ok(()));
    }

    /// The invariants hold through allocations, changes and frees, and a
    /// page-state run on no block, or past its block, is found.
    #[test]
    fn the_regions_invariants_hold_and_catch_strays() {
        let l = we_loader();
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(0x3000, PAG_COMMIT | RW, |v| { va = v; true }), NO_ERROR);
        let off = l.ext_offset(va).unwrap();
        assert_eq!(l.ext_set_mem(off, 0x1000, RW | PAG_GUARD), NO_ERROR);
        assert_eq!(l.shared.ext_mem.lock_or_recover().check_invariants(), Ok(()));
        assert_eq!(l.ext_free_mem(off), NO_ERROR);
        assert_eq!(l.shared.ext_mem.lock_or_recover().check_invariants(), Ok(()));
        // A stray run: page states on no allocated block.
        let mut stray = ExtMemory::default();
        let _ = stray.pages.allocate(0x10_0000, 0x1000, RW);
        assert!(stray.check_invariants().unwrap_err().contains("no allocated block"));
        // A run longer than its block.
        let mut long = ExtMemory::default();
        let base = long.alloc.alloc(0x1000).unwrap();
        let _ = long.pages.allocate(base, 0x2000, RW);
        assert!(long.check_invariants().unwrap_err().contains("past their block"));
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
        // Its tables and directories: in the slot past its memory, the pool
        // keeping its whole top but its own tables (ADR-0210).
        assert_eq!(pte_at(0), WE_EXT_BASE + u64::from(WE_EXT_SIZE));
        assert_eq!(pte_at(WE_EXT_SIZE - PAGE_SIZE) + 8, WE_EXT_DIRS, "the directories follow the tables");
        assert!(WE_EXT_DIRS + u64::from(WE_EXT_DIRECTORIES * PAGE_SIZE) <= WE_EXT_TABLES + u64::from(WE_EXT_TABLES_SIZE));
        assert_eq!(WE_POOL_ALLOC_END, WE_POOL_DIRS);
        // No guest address reaches them: the window ends before them, and
        // the 64-bit accessors refuse them.
        assert_eq!(l.ext_offset(WE_EXT_WINDOW + u64::from(WE_EXT_SIZE) + 8), None);
        assert!(l.guest_write_phys::<u64>(WE_EXT_TABLES, 7).is_none(), "no call writes them");
        assert!(l.guest_read_phys::<u64>(WE_EXT_DIRS).is_none(), "nor reads them");
        // Every directory entry starts not present: no table in use yet.
        assert!((0..WE_EXT_SIZE >> LARGE_SHIFT).all(|c| l.table_entry(pde_at(c)) == Some(0)));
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
        assert!(write_u32(&l, off + 0x3FFC, 0xC0DE).is_some());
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
        // The accessors reach committed pages only: not a reserved page, a
        // guard page, nor memory nobody allocated.
        assert!(read_u32(&l, roff).is_some(), "committed");
        assert!(read_u32(&l, roff + 0x2000).is_none(), "reserved");
        assert!(l.ext_write_bytes(roff + 0xFF0, &[0; 0x20]).is_some(), "two committed pages");
        assert!(l.ext_write_bytes(roff + 0x1FF0, &[0; 0x20]).is_none(), "into the reserved one");
        assert!(l.ext_read_bytes(0x8000_0000, 4).is_none(), "nobody's");
        assert!(write_u32(&l, WE_EXT_SIZE - 2, 0).is_none(), "past the region's end");
        assert_eq!(l.ext_set_mem(0x8000_0000, 0x1000, PAG_COMMIT | RW), ERROR_INVALID_ADDRESS);
        assert_eq!(l.ext_query_mem(0x8000_0000, 0x3000), (0x3000, PAG_FREE));
        // Freed: not present, once; given again, zeroed.
        assert_eq!(l.ext_free_mem(off), NO_ERROR);
        assert_eq!(l.ext_free_mem(off), ERROR_INVALID_ADDRESS, "freed once");
        assert_eq!(pte_access(entry(&l, off)), PageAccess::None);
        assert_eq!(l.ext_alloc_mem(0x4000, PAG_COMMIT | RW, |va| { got = va; true }), NO_ERROR);
        assert_eq!(l.ext_offset(got), Some(off), "the freed block again");
        assert_eq!(read_u32(&l, off + 0x3FFC), Some(0), "zeroed");
        // Given back to the host: only touched pages are resident.
        assert!(l.shared.guest_mem.discard_phys(phys(off), 0x4000), "a region's pages can be given back");
        assert!(!l.shared.guest_mem.discard_phys(0x10_0000, 0x1000), "never the low memory");
        assert!(!l.shared.guest_mem.discard_phys(phys(off) + 8, 0x1000), "page aligned only");
        // A place that cannot be written frees the block.
        assert_eq!(l.ext_alloc_mem(0x1000, PAG_COMMIT | RW, |_| false), ERROR_INVALID_PARAMETER);
        assert_eq!(l.ext_alloc_mem(0, PAG_COMMIT | RW, |_| true), ERROR_INVALID_PARAMETER);
        assert_eq!(l.ext_alloc_mem(WE_EXT_SIZE, RW, |_| true), ERROR_NOT_ENOUGH_MEMORY, "more than the region");
    }

    /// `DosWrite` from memory past 4 GB into a pipe and `DosRead` back into
    /// another block there, past one chunk (the write in two, the read as a
    /// pipe gives it, one chunk a call), the counts in places past 4 GB
    /// too; a buffer running past the region's end refused.
    #[test]
    fn reads_and_writes_reach_buffers_past_4_gb() {
        let l = we_loader();
        assert_eq!(l.dos_create_pipe(0x4500, 0x4504, 0), NO_ERROR);
        let (hr, hw) = (l.guest_read::<u32>(0x4500).unwrap(), l.guest_read::<u32>(0x4504).unwrap());
        let len = IO_CHUNK + 0x100;
        let mut src = 0u64;
        assert_eq!(l.ext_alloc_mem(len, PAG_COMMIT | RW, |va| { src = va; true }), NO_ERROR);
        let mut dst = 0u64;
        assert_eq!(l.ext_alloc_mem(len + 0x1000, PAG_COMMIT | RW, |va| { dst = va; true }), NO_ERROR);
        let (so, dof) = (l.ext_offset(src).unwrap(), l.ext_offset(dst).unwrap());
        let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        assert!(l.ext_write_bytes(so, &data).is_some());
        // The counts' place: past 4 GB as well, at the destination's end.
        let count = dst + u64::from(len);
        let writer = std::thread::scope(|scope| {
            let w = scope.spawn(|| l.ext_write(hw, so, len, count + 4));
            let mut got = Vec::new();
            while got.len() < len as usize {
                assert_eq!(l.ext_read(hr, dof + got.len() as u32, len - got.len() as u32, count), NO_ERROR);
                let n = read_u32(&l, dof + len).unwrap();
                assert!(n > 0 && n <= IO_CHUNK, "{n}");
                got.extend(l.ext_read_bytes(dof + got.len() as u32, n as usize).unwrap());
            }
            assert_eq!(got, data);
            w.join().unwrap()
        });
        assert_eq!(writer, NO_ERROR);
        assert_eq!(read_u32(&l, dof + len + 4), Some(len), "the write's count, whole");
        assert_eq!(l.ext_read(hr, WE_EXT_SIZE - 0x10, 0x20, 0), ERROR_INVALID_PARAMETER, "past the region's end");
        assert_eq!(l.ext_write(hw, WE_EXT_SIZE - 0x10, 0x20, 0), ERROR_INVALID_PARAMETER);
        assert_eq!(l.ext_read(hr, dof, 0x10, 0x8000_0000_0000), ERROR_INVALID_PARAMETER, "a count's place nobody can reach");
    }
}
