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

/// A piece of an access: a frame's memory, or zeros (a committed page no
/// touch has backed, read).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    Memory(u64),
    Zeros,
}

/// A large page's shift: 2 MB.
const LARGE_SHIFT: u32 = 21;

/// The most zeros written at once when freed frames cannot be given back.
const ZERO_CHUNK: usize = 1 << 20;

/// The most bytes `DosRead` / `DosWrite` move at once between a buffer
/// past 4 GB and a handle: a read goes through a scratch block of this
/// size below 4 GB, a write through a host buffer of it.
const IO_CHUNK: u32 = 1 << 20;

/// The region's frames (ADR-0210 stage 4): its memory in 4 KB frames,
/// handed to pages when first touched, never fixed to an offset. Fresh
/// frames are zero: a freed one goes back to the host (or is zeroed)
/// before it is free again.
#[derive(Debug, Default)]
pub struct Frames {
    /// Frames given back, to be handed out again (last first).
    free: Vec<u32>,
    /// Frames from here on were never handed out.
    next: u32,
}

/// How many frames the region has.
const FRAMES: u32 = WE_EXT_SIZE / PAGE_SIZE;

impl Frames {
    /// A frame for a page: its guest-physical address. None when every
    /// frame is in use, which the commit count keeps from happening.
    fn take(&mut self) -> Option<u64> {
        let frame = self.free.pop().or_else(|| (self.next < FRAMES).then(|| { self.next += 1; self.next - 1 }))?;
        Some(frame_phys(frame))
    }

    /// How many frames pages hold, or frees are giving back.
    fn in_use(&self) -> u32 {
        self.next - self.free.len() as u32
    }
}

/// Frame `frame`'s guest-physical address.
fn frame_phys(frame: u32) -> u64 {
    WE_EXT_BASE + u64::from(frame) * u64::from(PAGE_SIZE)
}

/// The frame at guest-physical `gpa`.
fn frame_of(gpa: u64) -> Option<u32> {
    let frame = u32::try_from((gpa.checked_sub(WE_EXT_BASE)?) / u64::from(PAGE_SIZE)).ok()?;
    (frame < FRAMES).then_some(frame)
}

/// The region's allocator, page states, frames and commit count, in
/// offsets from the window's start.
pub struct ExtMemory {
    alloc: MemoryManager,
    pages: PageMap,
    frames: Frames,
    /// Pages committed, each promised a frame (ADR-0210 decision 3): a
    /// commit past the frames fails at its call, so a touch always finds
    /// one. A free or decommit counts its pages off only once their frames
    /// are free again.
    committed: u32,
}

impl ExtMemory {
    /// Its invariants (ADR-0193 rule 8): the allocator's own, and every
    /// block's page states on an allocated block, within it. A block may
    /// be allocated without page states while `ext_free_mem` gives its
    /// pages back.
    pub fn check_invariants(&self) -> Result<(), String> {
        self.alloc.check_invariants()?;
        if self.frames.in_use() > self.committed || self.committed > FRAMES {
            return Err(format!("{} frames in use, {} pages committed of {FRAMES}", self.frames.in_use(), self.committed));
        }
        if (self.pages.committed_total() as u64) > u64::from(self.committed) {
            return Err(format!("{} pages committed, {} counted", self.pages.committed_total(), self.committed));
        }
        if let Some(&f) = self.frames.free.iter().find(|&&f| f >= self.frames.next) {
            return Err(format!("free frame {f} never handed out"));
        }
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
        ExtMemory { alloc: MemoryManager::new(0, WE_EXT_SIZE), pages: PageMap::default(), frames: Frames::default(), committed: 0 }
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

/// Offset `off`'s guest-physical address before frames (tests: a frame
/// at a known place).
#[cfg(test)]
fn phys(off: u32) -> u64 {
    WE_EXT_BASE + u64::from(off)
}

/// How many pages `cb` bytes at offset `off` span.
fn pages_spanned(off: u32, cb: u32) -> u32 {
    if cb == 0 { return 0; }
    let last = u64::from(off) + u64::from(cb) - 1;
    (last / u64::from(PAGE_SIZE) - u64::from(off / PAGE_SIZE) + 1) as u32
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

    /// The memory of offset `off`'s page for an access (a write when
    /// `write`), through its entry (ADR-0210: never its base plus the
    /// offset, so a page may lie at any frame): its frame's address; zeros
    /// for a read of a committed page no touch has backed yet; a frame
    /// taken now for a write to one. None for a page the access may not
    /// reach (nobody's, reserved, a guard page, read-only for a write).
    fn ext_translate(&self, ext: &mut ExtMemory, off: u32, write: bool) -> Option<Piece> {
        let entry = self.table_entry(pte_at(off))?;
        let access = pte_access(entry);
        let within = u64::from(off & (PAGE_SIZE - 1));
        if access.present() {
            return (!write || access.writable()).then(|| Piece::Memory(pte_frame(entry) + within));
        }
        let state = ext.pages.access_at(off)?;
        if entry != 0 || !state.present() || (write && !state.writable()) { return None; }
        if !write { return Some(Piece::Zeros); }
        let page = off & !(PAGE_SIZE - 1);
        let frame = self.back_page(ext, page, state)?;
        Some(Piece::Memory(frame + within))
    }

    /// Give committed page `page` a frame now, with the access `access`
    /// (a call writes it, or the program touched it): its frame's address.
    fn back_page(&self, ext: &mut ExtMemory, page: u32, access: PageAccess) -> Option<u64> {
        let frame = ext.frames.take()?;
        self.set_table_entry(pte_at(page), process_pte_phys(frame, access));
        let _ = self.settle_chunk(page >> LARGE_SHIFT);
        Some(frame)
    }

    /// `len` bytes at offset `off` as pieces, page by page through their
    /// entries (adjacent frames joined); None past the region's end or for
    /// a page not reachable (see `ext_translate`).
    fn ext_pieces(&self, ext: &mut ExtMemory, off: u32, len: usize, write: bool) -> Option<Vec<(Piece, usize)>> {
        let end = u64::from(off).checked_add(len as u64).filter(|&e| e <= u64::from(WE_EXT_SIZE))?;
        let mut pieces: Vec<(Piece, usize)> = Vec::new();
        let mut at = u64::from(off);
        if len == 0 { self.ext_translate(ext, off, write)?; }
        while at < end {
            let n = ((at | u64::from(PAGE_SIZE - 1)) + 1).min(end) - at;
            let piece = self.ext_translate(ext, at as u32, write)?;
            match (pieces.last_mut(), piece) {
                (Some((Piece::Memory(g), l)), Piece::Memory(gpa)) if *g + *l as u64 == gpa => *l += n as usize,
                (Some((Piece::Zeros, l)), Piece::Zeros) => *l += n as usize,
                _ => pieces.push((piece, n as usize)),
            }
            at += n;
        }
        Some(pieces)
    }

    /// Read `len` bytes at offset `off` of the region: only committed pages
    /// (see `ext_translate`). Translated and copied under the page states'
    /// lock, so no free gives a frame back in between.
    pub(crate) fn ext_read_bytes(&self, off: u32, len: usize) -> Option<Vec<u8>> {
        let mut ext = self.shared.ext_mem.lock_or_recover();
        let mut out = Vec::with_capacity(len);
        for (piece, n) in self.ext_pieces(&mut ext, off, len, false)? {
            match piece {
                Piece::Memory(gpa) => out.extend(self.shared.guest_mem.read_bytes_phys(gpa, n)?),
                Piece::Zeros => out.resize(out.len() + n, 0),
            }
        }
        Some(out)
    }

    /// Write `data` at offset `off` of the region: only committed, writable
    /// pages, all of them checked (and backed) before any byte is written
    /// (see [`Self::ext_read_bytes`]).
    #[must_use = "a failed write must fail the call"]
    pub(crate) fn ext_write_bytes(&self, off: u32, data: &[u8]) -> Option<()> {
        let mut ext = self.shared.ext_mem.lock_or_recover();
        let mut done = 0;
        for (piece, n) in self.ext_pieces(&mut ext, off, data.len(), true)? {
            let Piece::Memory(gpa) = piece else { return None };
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
    /// not present while it holds no frame (its table's memory given back),
    /// one large page where its 512 entries map 2 MB of frames in order
    /// with the same rights (ADR-0203 addendum, hardening), its page table
    /// otherwise. A page keeps its frame through a change of access (a
    /// guard page keeps its memory); one without a frame gets one only when
    /// `back` (a touch), else its entry stays empty until then (ADR-0210:
    /// frames on demand). True when a translation went (a large page split,
    /// or a 2 MB's table taken out), which every vCPU's TLB must then
    /// forget (the caller flushes). Called with the page states' lock held:
    /// a table given back while another change writes into it would lose
    /// that change's entries.
    #[must_use = "a lost translation must be flushed from the TLBs"]
    fn apply_ext_changes(&self, ext: &mut ExtMemory, changes: &[Change], back: bool) -> bool {
        for &(off, access) in changes {
            let entry = self.table_entry(pte_at(off)).unwrap_or(0);
            let frame = (entry != 0).then(|| pte_frame(entry));
            let frame = match frame {
                Some(f) => Some(f),
                None if back && access.present() => ext.frames.take(),
                None => None,
            };
            self.set_table_entry(pte_at(off), frame.map_or(0, |f| process_pte_phys(f, access)));
        }
        self.settle_chunks(changes.iter().map(|&(off, _)| off))
    }

    /// Settle each 2 MB holding one of `offs` (in order); true when a
    /// translation went.
    fn settle_chunks(&self, offs: impl Iterator<Item = u32>) -> bool {
        let mut lost = false;
        let mut last = None;
        for off in offs {
            let chunk = off >> LARGE_SHIFT;
            if last == Some(chunk) { continue; }
            last = Some(chunk);
            lost |= self.settle_chunk(chunk);
        }
        lost
    }

    /// Take the frames of `pages` from their entries (each entry emptied):
    /// the frames, to be given back once every TLB has forgotten them, and
    /// whether a translation went.
    fn drop_frames(&self, pages: impl Iterator<Item = u32> + Clone) -> (Vec<u32>, bool) {
        let mut frames = Vec::new();
        for page in pages.clone() {
            let entry = self.table_entry(pte_at(page)).unwrap_or(0);
            if entry == 0 { continue; }
            if let Some(f) = frame_of(pte_frame(entry)) { frames.push(f); }
            self.set_table_entry(pte_at(page), 0);
        }
        let lost = self.settle_chunks(pages);
        let any = !frames.is_empty();
        (frames, lost || any)
    }

    /// Give `frames` back: their host memory first (`discard_phys`, runs of
    /// adjacent frames at once; zeroed where that fails), so a frame is zero
    /// when it is handed out again. After every TLB has forgotten them.
    fn release_frames(&self, frames: &mut [u32]) {
        frames.sort_unstable();
        let mut i = 0;
        while i < frames.len() {
            let mut j = i + 1;
            while j < frames.len() && frames[j] == frames[j - 1] + 1 { j += 1; }
            let (gpa, len) = (frame_phys(frames[i]), (j - i) * PAGE_SIZE as usize);
            if !self.shared.guest_mem.discard_phys(gpa, len) && !self.zero_phys(gpa, len) {
                log::warn!("WE memory past 4 GB: frames at {gpa:#x} freed but neither given back nor zeroed");
            }
            i = j;
        }
    }

    /// Give 2 MB `chunk` of the region the directory entry its page table
    /// calls for; true when a translation went (see `apply_ext_changes`).
    fn settle_chunk(&self, chunk: u32) -> bool {
        let base = chunk << LARGE_SHIFT;
        let Some(entries) = (0..PAGE_SIZE / 8).map(|i| self.table_entry(pte_at(base + i * PAGE_SIZE))).collect::<Option<Vec<u64>>>()
        else { return false };
        let empty = entries.iter().all(|&e| e == 0);
        let any_present = entries.iter().any(|&e| pte_access(e).present());
        let want = if empty || !any_present { 0 } else { large_pde_for(&entries).unwrap_or_else(|| table_pde(table_at(chunk))) };
        let Some(now) = self.table_entry(pde_at(chunk)) else { return false };
        if now != want { self.set_table_entry(pde_at(chunk), want); }
        // An empty 2 MB's table: its memory back to the host, read as zero
        // (no entry, no frame) when it is next used. A table holding frames
        // of pages without access (guard pages) is kept, not present.
        if empty && now != 0 && !self.shared.guest_mem.discard_phys(table_at(chunk), PAGE_SIZE as usize) {
            log::debug!("WE memory past 4 GB: chunk {chunk}'s empty table kept");
        }
        (is_large_pde(now) && !is_large_pde(want)) || (now != 0 && want == 0)
    }

    /// Zero `len` bytes at guest-physical `gpa`: frames being freed whose
    /// host memory could not be given back.
    fn zero_phys(&self, gpa: u64, len: usize) -> bool {
        let zeros = vec![0u8; ZERO_CHUNK];
        (0..len).step_by(ZERO_CHUNK).all(|done| {
            let n = (len - done).min(ZERO_CHUNK);
            self.shared.guest_mem.write_bytes_phys(gpa + done as u64, &zeros[..n]).is_some()
        })
    }

    /// `DosAllocMem` in the region past 4 GB (`cb` bytes with `flag`):
    /// the block's address in the window goes to `place`, which false from
    /// frees it again. Its pages get frames when first touched; committed
    /// ones are counted against the frames now.
    pub(crate) fn ext_alloc_mem(&self, cb: u32, flag: u32, place: impl FnOnce(u64) -> bool) -> u32 {
        if !Self::alloc_mem_args_valid(cb, flag) { return ERROR_INVALID_PARAMETER; }
        if !self.shared.we_ext.load(Ordering::Acquire) { return ERROR_NOT_ENOUGH_MEMORY; }
        let size = cb.div_ceil(PAGE_SIZE) * PAGE_SIZE;
        let pages = size / PAGE_SIZE;
        // The block, its page states and its count in one hold, so a free
        // in between cannot see the one without the others.
        let changes = {
            let mut ext = self.shared.ext_mem.lock_or_recover();
            let commit = if flag & PAG_COMMIT != 0 { pages } else { 0 };
            if ext.committed.checked_add(commit).is_none_or(|c| c > FRAMES) { return ERROR_NOT_ENOUGH_MEMORY; }
            let Some(off) = ext.alloc.alloc(cb) else { return ERROR_NOT_ENOUGH_MEMORY };
            ext.alloc.take_pending();
            ext.committed += commit;
            let changes = ext.pages.allocate(off, size, flag);
            // Not backed: every entry stays empty until a touch.
            let lost = self.apply_ext_changes(&mut ext, &changes, false);
            ext.checked("DosAllocMem");
            (off, lost)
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

    /// `DosFreeMem` of the block at offset `off`: its entries emptied,
    /// every vCPU's TLB flushed, then its frames given back (their host
    /// memory first, `release_frames`), and only then the block free for
    /// another allocation and its pages counted off.
    pub(crate) fn ext_free_mem(&self, off: u32) -> u32 {
        let (mut frames, committed) = {
            let mut ext = self.shared.ext_mem.lock_or_recover();
            let Some(size) = ext.alloc.block_size(off) else { return ERROR_INVALID_ADDRESS };
            let committed = ext.pages.committed_pages(off).unwrap_or(0) as u32;
            // A second free of the block finds no page states: refused.
            if ext.pages.free(off).is_none() { return ERROR_INVALID_ADDRESS; }
            let (frames, _) = self.drop_frames((off..off + size).step_by(PAGE_SIZE as usize));
            ext.checked("DosFreeMem");
            (frames, committed)
        };
        // Flushed whether or not a translation went: the pages go.
        self.flush_tlbs();
        self.release_frames(&mut frames);
        let mut ext = self.shared.ext_mem.lock_or_recover();
        ext.frames.free.extend(frames);
        ext.committed -= committed;
        ext.alloc.free(off);
        ext.alloc.take_pending();
        ext.checked("DosFreeMem");
        NO_ERROR
    }

    /// `DosSetMem` on `cb` bytes at offset `off` with `flag`: memory no
    /// block holds is `ERROR_INVALID_ADDRESS`; a commit past the frames
    /// `ERROR_NOT_ENOUGH_MEMORY`. Committed pages get frames when touched;
    /// decommitted ones lose theirs, given back after the flush.
    pub(crate) fn ext_set_mem(&self, off: u32, cb: u32, flag: u32) -> u32 {
        let (mut frames, decommitted, lost, downgrade) = {
            let mut ext = self.shared.ext_mem.lock_or_recover();
            // Committing commits every page of the range, or none of them
            // (`set` refuses a committed one): counted before.
            let commit = if flag & PAG_COMMIT != 0 { pages_spanned(off, cb) } else { 0 };
            if ext.committed.checked_add(commit).is_none_or(|c| c > FRAMES) {
                return if ext.pages.contains(off) { ERROR_NOT_ENOUGH_MEMORY } else { ERROR_INVALID_ADDRESS };
            }
            let outcome = match ext.pages.set(off, cb, flag) {
                None => return ERROR_INVALID_ADDRESS,
                Some(Err(e)) => return e,
                Some(Ok(o)) => o,
            };
            ext.committed += outcome.committed.len() as u32;
            let lost = self.apply_ext_changes(&mut ext, &outcome.changes, false);
            let (frames, dropped) = self.drop_frames(outcome.decommitted.iter().copied());
            ext.checked("DosSetMem");
            (frames, outcome.decommitted.len() as u32, lost || dropped, outcome.downgrade)
        };
        if downgrade || lost {
            self.flush_tlbs();
        }
        if decommitted > 0 {
            self.release_frames(&mut frames);
            let mut ext = self.shared.ext_mem.lock_or_recover();
            ext.frames.free.extend(frames);
            ext.committed -= decommitted;
            ext.checked("DosSetMem");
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
        // A touch backs the page (ADR-0210: frames on demand).
        let lost = {
            let mut ext = self.shared.ext_mem.lock_or_recover();
            let (kind, changes) = ext.pages.fault(off, write, fetch)?;
            let lost = self.apply_ext_changes(&mut ext, &changes, true);
            ext.checked("a page fault");
            (kind, lost)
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
        assert_eq!(pde(chunk), 0, "no frame before a touch");
        // Touched in order: the fresh region's first 512 frames, aligned.
        for page in (mid..mid + (1 << LARGE_SHIFT)).step_by(PAGE_SIZE as usize) {
            assert_eq!(l.ext_fault(page, true, false), Some(FaultKind::Retry));
        }
        assert!(is_large_pde(pde(chunk)), "{:#x}", pde(chunk));
        assert_eq!(pde(chunk) & 0x000F_FFFF_FFE0_0000, frame_phys(0), "maps its frames");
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
        // A's second page mapped at B's frame, out of order.
        assert!(write_u32(&l, bo, 0).is_some());
        let fb = pte_frame(entry(&l, bo));
        let second = ao + 0x1000;
        l.set_table_entry(pte_at(second), process_pte_phys(fb, PageAccess::ReadWrite));
        let data: Vec<u8> = (0..16).collect();
        assert!(l.ext_write_bytes(second - 8, &data).is_some(), "across the edge");
        assert_eq!(l.ext_read_bytes(ao + 0xFF8, 8), Some(data[..8].to_vec()), "before the edge, in A's first frame");
        assert_eq!(l.ext_read_bytes(bo, 8), Some(data[8..].to_vec()), "after it, in B's frame");
        assert_eq!(l.ext_read_bytes(second - 8, 16), Some(data.clone()), "read back whole through the entries");
        assert_eq!(l.we_read_bytes(a + 0xFF8, 16), Some(data.clone()), "at the program's own address");
        // A read-only page: the write fails whole.
        l.set_table_entry(pte_at(second), process_pte_phys(fb, PageAccess::Read));
        assert!(l.ext_write_bytes(second - 4, &[0xAA; 8]).is_none());
        assert_eq!(l.ext_read_bytes(ao + 0xFFC, 4), Some(data[4..8].to_vec()), "nothing written before it");
        // No physical address past 4 GB reaches the region.
        assert!(l.guest_read_phys::<u32>(phys(ao)).is_none() && l.guest_write_bytes_phys(phys(ao), &[1]).is_none());
        // Its own entry again (none: never touched), so B's frame is freed once.
        l.set_table_entry(pte_at(second), 0);
        assert_eq!(l.ext_free_mem(ao), NO_ERROR);
        assert_eq!(l.ext_free_mem(bo), NO_ERROR);
    }

    /// Frames on demand (ADR-0210 stage 4): a committed block takes no
    /// frame until touched, a touch takes one, a free gives every one back
    /// and counts its pages off; a commit past the frames fails at its call.
    #[test]
    fn frames_are_taken_when_touched_and_given_back() {
        let l = we_loader();
        let state = || { let e = l.shared.ext_mem.lock_or_recover(); (e.frames.in_use(), e.committed) };
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(1 << 30, PAG_COMMIT | RW, |v| { va = v; true }), NO_ERROR);
        let off = l.ext_offset(va).unwrap();
        assert_eq!(state(), (0, (1 << 30) / PAGE_SIZE), "a gigabyte committed, no frame");
        assert_eq!(l.ext_fault(off + 0x1234_5000, true, false), Some(FaultKind::Retry));
        assert!(write_u32(&l, off + 0x3000_0000, 5).is_some());
        assert_eq!(state().0, 2, "two touched pages, two frames");
        assert_eq!(read_u32(&l, off + 0x3000_0000), Some(5));
        // Decommitting a touched page gives its frame back.
        assert_eq!(l.ext_set_mem(off + 0x3000_0000, 0x1000, PAG_DECOMMIT), NO_ERROR);
        assert_eq!(state(), (1, (1 << 30) / PAGE_SIZE - 1));
        assert_eq!(l.ext_free_mem(off), NO_ERROR);
        assert_eq!(state(), (0, 0), "every frame back, every page counted off");
        // A frame given back is taken again, zero.
        assert_eq!(l.ext_alloc_mem(0x1000, PAG_COMMIT | RW, |v| { va = v; true }), NO_ERROR);
        let off = l.ext_offset(va).unwrap();
        assert_eq!(read_u32(&l, off), Some(0));
        assert!(write_u32(&l, off, 9).is_some());
        assert_eq!(l.shared.ext_mem.lock_or_recover().frames.free.len(), 1, "the other freed frame waits");
        assert_eq!(l.ext_free_mem(off), NO_ERROR);
        // The commit count: past the frames, refused at the call.
        l.shared.ext_mem.lock_or_recover().committed = FRAMES - 1;
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | RW, |_| true), ERROR_NOT_ENOUGH_MEMORY);
        assert_eq!(l.ext_alloc_mem(0x2000, RW, |v| { va = v; true }), NO_ERROR, "reserving costs no frame");
        let off = l.ext_offset(va).unwrap();
        assert_eq!(l.ext_set_mem(off, 0x2000, PAG_COMMIT | RW), ERROR_NOT_ENOUGH_MEMORY);
        assert_eq!(l.ext_set_mem(off, 0x1000, PAG_COMMIT | RW), NO_ERROR, "the last frame");
        assert_eq!(l.ext_free_mem(off), NO_ERROR);
        assert_eq!(l.shared.ext_mem.lock_or_recover().committed, FRAMES - 1);
        l.shared.ext_mem.lock_or_recover().committed = 0;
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
        assert_eq!(l.table_entry(pde_at(chunk)), Some(0), "committed, not touched: no table yet");
        assert_eq!(read_u32(&l, ao), Some(0), "read as zeros");
        assert_eq!(l.table_entry(pde_at(chunk)), Some(0), "a read takes no frame");
        assert!(write_u32(&l, ao, 1).is_some());
        assert_eq!(l.table_entry(pde_at(chunk)), Some(table_pde(table_at(chunk))), "put in with its first frame");
        // The reserved one alone: no page present, the table taken out.
        assert_eq!(l.ext_free_mem(ao), NO_ERROR);
        assert_eq!(l.table_entry(pde_at(chunk)), Some(0));
        assert!(read_u32(&l, bo).is_none(), "reserved: not reached");
        // Committed by DosSetMem: put in again, the page reached and zero.
        assert_eq!(l.ext_set_mem(bo, 0x1000, PAG_COMMIT | RW), NO_ERROR);
        assert_eq!(read_u32(&l, bo), Some(0));
        assert!(write_u32(&l, bo, 2).is_some());
        assert_eq!(l.table_entry(pde_at(chunk)), Some(table_pde(table_at(chunk))));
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
        assert_eq!(entry(&l, off), 0, "committed, no frame before a touch");
        assert!(write_u32(&l, off + 0x3FFC, 0xC0DE).is_some());
        assert!(frame_of(pte_frame(entry(&l, off + 0x3000))).is_some(), "a frame of the region for the page written");
        assert_eq!(pte_access(entry(&l, off + 0x3000)), PageAccess::ReadWrite);
        assert_eq!(entry(&l, off), 0, "the others still without");
        assert_eq!(l.ext_query_mem(off, 0x10000), (0x4000, PAG_COMMIT | RW | PAG_BASE));
        // Reserved pages, committed by DosSetMem; a guard page.
        let mut res = 0u64;
        assert_eq!(l.ext_alloc_mem(0x3000, RW, |va| { res = va; true }), NO_ERROR);
        let roff = l.ext_offset(res).unwrap();
        assert_eq!(pte_access(entry(&l, roff)), PageAccess::None, "reserved: not present");
        assert_eq!(l.ext_query_mem(roff, 0x1000).1 & PAG_COMMIT, 0);
        assert_eq!(l.ext_set_mem(roff, 0x2000, PAG_COMMIT | RW), NO_ERROR);
        assert_eq!(entry(&l, roff + 0x1000), 0, "committed: a frame at the touch");
        assert_eq!(l.ext_set_mem(roff + 0x1000, 0x1000, RW | PAG_GUARD), NO_ERROR);
        assert_eq!(l.ext_fault(roff + 0x1000, true, false), Some(FaultKind::Guard));
        assert_eq!(pte_access(entry(&l, roff + 0x1000)), PageAccess::ReadWrite, "backed as its guard went");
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
