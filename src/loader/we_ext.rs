// SPDX-License-Identifier: GPL-3.0-or-later
//! WE programs' memory past 4 GB (ADR-0203 addendum 2026-12-18, ADR-0210):
//! its frames, 3 GB of guest-physical memory at `WE_EXT_BASE` and, where
//! the host's setting allows more, regions added when a commit needs them,
//! handed to pages when first touched; and its address space, the reservation area at
//! `WE_EXT_AREA` (512 GB, 64 GB of it), mapped by tables made on demand in
//! the first frames' KVM slot, which no guest address reaches.
//!
//! Its allocator and page states work in 64-bit offsets from the area's
//! start, its page states in runs (`page_map::Runs`), and its changes in spans
//! walked 2 MB by 2 MB over those holding frames, so a reservation of
//! gigabytes costs a few words and a call on it touches only memory in
//! use. Only a WE program's memory calls allocate there: with
//! `WRP_OBJ_AREA`, and with `OBJ_ANY` when the pool has no room (before
//! the pool with `WARPINE_HIGH_MEMORY=area`, for tests). They reach it
//! through the call boundary's route of their own (`we_exec.rs`), page by
//! page through its entries.

use super::guest_ptr::GuestPtr;
use std::collections::BTreeMap;
use std::os::fd::{AsFd, OwnedFd};
use std::sync::atomic::Ordering;

use super::constants::*;
use super::managers::MemoryManager;
use super::mutex_ext::MutexExt;
use super::paging::{is_large_pde, large_pde_for, process_pte_phys, pte_access, pte_frame, table_pde, PageAccess};
use super::vmem::{Change, FaultKind, PageMap, Span};
use crate::desktop::pixmap::sealed_size;

/// A piece of an access: a frame's memory, or zeros (a committed page no
/// touch has backed, read).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    Memory(u64),
    Zeros,
}

/// A large page's shift: 2 MB.
const LARGE_SHIFT: u32 = 21;

/// A page's bytes, at 64 bits.
const PAGE: u64 = PAGE_SIZE as u64;

/// The most zeros written at once when freed frames cannot be given back.
const ZERO_CHUNK: usize = 1 << 20;

/// The most bytes `DosRead` / `DosWrite` move at once between a buffer
/// past 4 GB and a handle: a read goes through a scratch block of this
/// size below 4 GB, a write through a host buffer of it.
const IO_CHUNK: u32 = 1 << 20;

/// The frames (ADR-0210 stage 4): the regions' memory in 4 KB frames,
/// handed to pages when first touched, never fixed to an offset. Fresh
/// frames are zero: a freed one goes back to the host (or is zeroed)
/// before it is free again.
#[derive(Debug, Default)]
pub struct Frames {
    /// Frames given back, to be handed out again (last first).
    free: Vec<u32>,
    /// Frames from here on were never handed out.
    next: u32,
    /// Frames there is memory for: the first region's, and those of every
    /// region added since (`Loader::frames_for`).
    have: u32,
}

/// How many frames the first region has, and each added one.
const FIRST_FRAMES: u32 = WE_EXT_SIZE / PAGE_SIZE;
const MORE_FRAMES: u32 = (WE_EXT_MORE_SIZE / PAGE) as u32;

impl Frames {
    /// A frame for a page: its guest-physical address. None when every
    /// frame is in use, which the commit count keeps from happening.
    fn take(&mut self) -> Option<u64> {
        let frame = self.free.pop().or_else(|| (self.next < self.have).then(|| { self.next += 1; self.next - 1 }))?;
        Some(frame_phys(frame))
    }

    /// How many frames pages hold, or frees are giving back.
    fn in_use(&self) -> u32 {
        self.next - self.free.len() as u32
    }
}

/// Frame `frame`'s guest-physical address: in the first region, or in the
/// added ones, which follow each other from `WE_EXT_MORE_BASE`.
fn frame_phys(frame: u32) -> u64 {
    match frame.checked_sub(FIRST_FRAMES) {
        None => WE_EXT_BASE + u64::from(frame) * PAGE,
        Some(more) => WE_EXT_MORE_BASE + u64::from(more) * PAGE,
    }
}

/// The frame at guest-physical `gpa`; None for memory that is no frame
/// (the tables past the first region's).
fn frame_of(gpa: u64) -> Option<u32> {
    if let Some(at) = gpa.checked_sub(WE_EXT_MORE_BASE) {
        let more = u32::try_from(at / PAGE).ok().filter(|&f| f < WE_EXT_MORE_REGIONS * MORE_FRAMES)?;
        return Some(FIRST_FRAMES + more);
    }
    u32::try_from(gpa.checked_sub(WE_EXT_BASE)? / PAGE).ok().filter(|&f| f < FIRST_FRAMES)
}

/// Whether an added region starts at `gpa`. The memory before it is
/// another mapping of the host's, so a run of frames ends there though
/// their numbers go on, and between added regions their addresses too.
fn starts_region(gpa: u64) -> bool {
    gpa.checked_sub(WE_EXT_MORE_BASE).is_some_and(|at| at.is_multiple_of(WE_EXT_MORE_SIZE))
}

/// How much memory, in bytes, the frames can be on a machine whose physical
/// addresses have `bits` bits: the first region, and those of the added
/// ones that end within them (ADR-0242).
pub(crate) fn frames_within(bits: u8) -> u64 {
    let end = 1u64.checked_shl(bits.into()).unwrap_or(u64::MAX);
    let more = (end.saturating_sub(WE_EXT_MORE_BASE) / WE_EXT_MORE_SIZE).min(WE_EXT_MORE_REGIONS.into());
    u64::from(WE_EXT_SIZE) + more * WE_EXT_MORE_SIZE
}

/// The physical address bits a program's CPU needs for `frames` bytes of
/// frames: enough for the last region's end, and no fewer than a CPU whose
/// CPUID names no width has.
pub(crate) fn phys_bits_for(frames: u64) -> u8 {
    let more = frames.saturating_sub(WE_EXT_SIZE.into()).div_ceil(WE_EXT_MORE_SIZE);
    let end = WE_EXT_MORE_BASE + more * WE_EXT_MORE_SIZE;
    (end.next_power_of_two().trailing_zeros() as u8).max(PHYS_BITS_UNNAMED)
}

/// A block of the area that is a file's memory ([`super::Loader::ext_alloc_shared`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct SharedBlock {
    /// Its offset in the area.
    pub off: u64,
    /// Its place in the region for such memory, and its size.
    place: u64,
    size: u64,
}

/// The area's allocator, page states, frames and commit count, in offsets
/// from its start.
pub struct ExtMemory {
    /// The area's size in bytes: the address space offsets lie in.
    size: u64,
    /// The most pages it may commit: the host's setting, in frames.
    limit: u32,
    alloc: MemoryManager<u64>,
    pages: PageMap<u64>,
    frames: Frames,
    /// Pages committed, each promised a frame (ADR-0210 decision 3): a
    /// commit past the frames fails at its call, so a touch always finds
    /// one. A free or decommit counts its pages off only once their frames
    /// are free again.
    committed: u32,
    /// How many frames each 2 MB of the area holds (none: not listed), so
    /// a change walks only the 2 MBs in use, never every page reserved.
    chunk_frames: BTreeMap<u64, u32>,
    /// The places in the region of shared memory (`WE_SHARED_BASE`), and
    /// how many of the area's pages lead there: no frames, though 2 MBs
    /// hold them as such.
    shared_places: MemoryManager<u64>,
    shared_pages: u32,
    /// That region is there, and KVM knows it.
    has_shared: bool,
}

impl ExtMemory {
    /// Its invariants (ADR-0193 rule 8): the allocator's own, every
    /// block's page states on an allocated block within the area, the
    /// commit count over the pages committed and the frames in use, and
    /// the frames 2 MBs hold among those in use. A block may be allocated
    /// without page states while `ext_free_mem` gives its pages back.
    pub fn check_invariants(&self) -> Result<(), String> {
        self.alloc.check_invariants()?;
        if self.frames.in_use() > self.committed || self.committed > self.limit.min(self.frames.have) {
            return Err(format!("{} frames in use, {} pages committed of {}, memory for {}",
                               self.frames.in_use(), self.committed, self.limit, self.frames.have));
        }
        if (self.pages.committed_total() as u64) > u64::from(self.committed) {
            return Err(format!("{} pages committed, {} counted", self.pages.committed_total(), self.committed));
        }
        if let Some(&f) = self.frames.free.iter().find(|&&f| f >= self.frames.next) {
            return Err(format!("free frame {f} never handed out"));
        }
        let held: u64 = self.chunk_frames.values().map(|&n| u64::from(n)).sum();
        if held > u64::from(self.frames.in_use()) + u64::from(self.shared_pages) || self.chunk_frames.values().any(|&n| n == 0 || n > PAGE_SIZE / 8) {
            return Err(format!("2 MBs hold {held} frames, {} in use and {} pages shared", self.frames.in_use(), self.shared_pages));
        }
        for (base, bytes) in self.pages.spans() {
            match self.alloc.block_size(base) {
                Some(size) if bytes <= size => {}
                Some(size) => return Err(format!("page states at {base:#x} (+{bytes:#x}) past their block's {size:#x}")),
                None => return Err(format!("page states at {base:#x} on no allocated block")),
            }
            if base + bytes > self.size {
                return Err(format!("page states at {base:#x} (+{bytes:#x}) past the area"));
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

    /// A frame went to a page of 2 MB `chunk`.
    fn gained(&mut self, chunk: u64) {
        *self.chunk_frames.entry(chunk).or_insert(0) += 1;
    }

    /// A page of 2 MB `chunk` lost its frame.
    fn lost(&mut self, chunk: u64) {
        if let Some(n) = self.chunk_frames.get_mut(&chunk) {
            *n -= 1;
            if *n == 0 { self.chunk_frames.remove(&chunk); }
        }
    }

    /// The 2 MBs holding frames among those `first`..`end` (offsets) touch.
    fn chunks_in_use(&self, first: u64, end: u64) -> Vec<u64> {
        if end <= first { return Vec::new(); }
        self.chunk_frames.range(first >> LARGE_SHIFT..=(end - 1) >> LARGE_SHIFT).map(|(&c, _)| c).collect()
    }
}

impl Default for ExtMemory {
    fn default() -> Self {
        Self::of_size(WE_EXT_AREA_DEFAULT, WE_EXT_FRAMES_DEFAULT)
    }
}

impl ExtMemory {
    /// An empty area of `size` bytes of address space, at most `frames`
    /// bytes of it committed at a time.
    pub(crate) fn of_size(size: u64, frames: u64) -> Self {
        ExtMemory {
            size,
            limit: u32::try_from(frames / PAGE).unwrap_or(u32::MAX),
            alloc: MemoryManager::new(0, size),
            pages: PageMap::default(),
            frames: Frames { have: FIRST_FRAMES, ..Frames::default() },
            committed: 0,
            chunk_frames: BTreeMap::new(),
            shared_places: MemoryManager::new(0, WE_SHARED_SIZE),
            shared_pages: 0,
            has_shared: false,
        }
    }
}

/// Where offset `off`'s page-table entry lies: guest-physical, in the
/// slot's tables past the frames (ADR-0210), mapped by no guest address.
fn pte_at(off: u64) -> u64 {
    WE_EXT_TABLES + off / PAGE * 8
}

/// Where 2 MB `chunk`'s directory entry lies.
fn pde_at(chunk: u64) -> u64 {
    WE_EXT_DIRS + chunk * 8
}

/// Where 2 MB `chunk`'s page table lies.
fn table_at(chunk: u64) -> u64 {
    WE_EXT_TABLES + chunk * PAGE
}

/// How many pages `cb` bytes at offset `off` span.
fn pages_spanned(off: u64, cb: u64) -> u64 {
    if cb == 0 { return 0; }
    let last = off.saturating_add(cb - 1);
    last / PAGE - off / PAGE + 1
}

/// Offset `off`'s address in the program's reservation area.
fn area(off: u64) -> u64 {
    WE_EXT_AREA + off
}

/// The pages `first`..`end` (offsets) of 2 MB `chunk`.
fn pages_of_chunk(chunk: u64, first: u64, end: u64) -> impl Iterator<Item = u64> {
    let lo = first.max(chunk << LARGE_SHIFT);
    let hi = end.min((chunk + 1) << LARGE_SHIFT);
    (lo..hi).step_by(PAGE_SIZE as usize)
}

/// The area's offset a WE program's address `va` names; None outside it
/// or when the process has no such memory.
pub(crate) fn area_offset(shared: &super::SharedState, va: u64) -> Option<u64> {
    if !shared.we_ext.load(Ordering::Acquire) { return None; }
    va.checked_sub(WE_EXT_AREA).filter(|&off| off < shared.ext_area.load(Ordering::Acquire))
}

/// `--gdb` reading the area at offset `off` into `data` (ADR-0210): page
/// by page through the entries, a page with a frame read whatever its
/// access (a debugger sees a guard page's memory), a committed page no
/// touch has backed as zeros; it stops at the first page no block
/// commits, or the area's end. The bytes read. Under the page states'
/// lock, so no free gives a frame back meanwhile.
pub(crate) fn debugger_read(shared: &super::SharedState, off: u64, data: &mut [u8]) -> usize {
    let ext = shared.ext_mem.lock_or_recover();
    let mut done = 0;
    while done < data.len() {
        let at = off + done as u64;
        if at >= ext.size { break; }
        let n = (((at | (PAGE - 1)) + 1 - at) as usize).min(data.len() - done);
        let Some(entry) = shared.guest_mem.read_phys::<u64>(pte_at(at)) else { break };
        if entry != 0 {
            let Some(bytes) = shared.guest_mem.read_bytes_phys(pte_frame(entry) + (at & (PAGE - 1)), n) else { break };
            data[done..done + n].copy_from_slice(&bytes);
        } else if ext.pages.query(at, 1).is_some_and(|(_, flags)| flags & PAG_COMMIT != 0) {
            data[done..done + n].fill(0);
        } else {
            break;
        }
        done += n;
    }
    done
}

/// `--gdb` writing `data` at offset `off` of the area: only pages holding
/// a frame, whatever their access (a debugger may change read-only data),
/// all of them checked before any byte is written; false for a page
/// without one (reserved, or committed and never touched: the program's
/// first touch gives it its frame).
pub(crate) fn debugger_write(shared: &super::SharedState, off: u64, data: &[u8]) -> bool {
    let ext = shared.ext_mem.lock_or_recover();
    let Some(end) = off.checked_add(data.len() as u64).filter(|&e| e <= ext.size) else { return false };
    let mut pieces = Vec::new();
    let mut at = off;
    while at < end {
        let n = ((at | (PAGE - 1)) + 1).min(end) - at;
        match shared.guest_mem.read_phys::<u64>(pte_at(at)) {
            Some(entry) if entry != 0 => pieces.push((pte_frame(entry) + (at & (PAGE - 1)), n as usize)),
            _ => return false,
        }
        at += n;
    }
    let mut done = 0;
    pieces.into_iter().all(|(gpa, n)| {
        let ok = shared.guest_mem.write_bytes_phys(gpa, &data[done..done + n]).is_some();
        done += n;
        ok
    })
}

impl super::Loader {
    /// The physical address bits the CPUs of this process's threads name
    /// (ADR-0242): those its memory past 4 GB needs, when it has some.
    pub(crate) fn we_phys_bits(&self) -> u8 {
        if !self.shared.we_ext.load(Ordering::Acquire) { return PHYS_BITS_UNNAMED; }
        phys_bits_for(self.shared.ext_frames.load(Ordering::Acquire))
    }

    /// The area's offset a WE program's address `va` names (see
    /// [`area_offset`]).
    pub(crate) fn ext_offset(&self, va: u64) -> Option<u64> {
        area_offset(&self.shared, va)
    }

    /// The memory of offset `off`'s page for an access (a write when
    /// `write`), through its entry (ADR-0210: never its base plus the
    /// offset, so a page may lie at any frame): its frame's address; zeros
    /// for a read of a committed page no touch has backed yet; a frame
    /// taken now for a write to one. None for a page the access may not
    /// reach (nobody's, reserved, a guard page, read-only for a write).
    fn ext_translate(&self, ext: &mut ExtMemory, off: u64, write: bool) -> Option<Piece> {
        let entry = self.table_entry(pte_at(off))?;
        let access = pte_access(entry);
        let within = off & (PAGE - 1);
        if access.present() {
            return (!write || access.writable()).then(|| Piece::Memory(pte_frame(entry) + within));
        }
        let state = ext.pages.access_at(off)?;
        if entry != 0 || !state.present() || (write && !state.writable()) { return None; }
        if !write { return Some(Piece::Zeros); }
        let frame = self.back_page(ext, off & !(PAGE - 1), state)?;
        Some(Piece::Memory(frame + within))
    }

    /// Whether `commit` more pages can be promised a frame: within the
    /// process's limit, and with memory there for them, the next regions
    /// added now if it takes them (ADR-0210 decision 2). A region stays
    /// once added; its untouched pages cost the host nothing. False when
    /// the limit, the host's mapping or KVM refuses: the commit fails at
    /// its call. (The host backs a page only when it is touched: that it
    /// can is what the limit is for, `cgroup::memory_bound`.)
    fn frames_for(&self, ext: &mut ExtMemory, commit: u32) -> bool {
        let Some(want) = ext.committed.checked_add(commit).filter(|&n| n <= ext.limit) else { return false };
        while ext.frames.have < want {
            let base = frame_phys(ext.frames.have);
            // The same region again when it was mapped but KVM refused it.
            let Some(region) = self.shared.guest_mem.add_region(base, WE_EXT_MORE_SIZE) else {
                log::warn!("WE memory past 4 GB: the host has no memory for more frames at {base:#x}");
                return false;
            };
            if let Err(e) = self.vm.register_guest_memory_slot(region.slot, region.base, region.size, region.host_addr()) {
                log::warn!("WE memory past 4 GB: more frames at {base:#x} could not be registered: {e}");
                return false;
            }
            if !self.shared.guest_mem.advise_huge_phys(base, WE_EXT_MORE_SIZE as usize) {
                log::debug!("WE memory past 4 GB: no transparent huge pages for the frames at {base:#x}");
            }
            ext.frames.have += MORE_FRAMES;
            log::debug!("WE memory past 4 GB: 4 GB more of frames at {base:#x}");
        }
        true
    }

    /// Give committed page `page` a frame now, with the access `access`
    /// (a call writes it, or the program touched it): its frame's address.
    fn back_page(&self, ext: &mut ExtMemory, page: u64, access: PageAccess) -> Option<u64> {
        let frame = ext.frames.take()?;
        self.set_table_entry(pte_at(page), process_pte_phys(frame, access));
        ext.gained(page >> LARGE_SHIFT);
        let _ = self.settle_reached(ext, page >> LARGE_SHIFT);
        Some(frame)
    }

    /// `len` bytes at offset `off` as pieces, page by page through their
    /// entries (adjacent frames joined); None past the area's end or for
    /// a page not reachable (see `ext_translate`).
    fn ext_pieces(&self, ext: &mut ExtMemory, off: u64, len: usize, write: bool) -> Option<Vec<(Piece, usize)>> {
        let end = off.checked_add(len as u64).filter(|&e| e <= ext.size)?;
        let mut pieces: Vec<(Piece, usize)> = Vec::new();
        let mut at = off;
        if len == 0 { self.ext_translate(ext, off, write)?; }
        while at < end {
            let n = ((at | (PAGE - 1)) + 1).min(end) - at;
            let piece = self.ext_translate(ext, at, write)?;
            match (pieces.last_mut(), piece) {
                (Some((Piece::Memory(g), l)), Piece::Memory(gpa)) if *g + *l as u64 == gpa && !starts_region(gpa) => *l += n as usize,
                (Some((Piece::Zeros, l)), Piece::Zeros) => *l += n as usize,
                _ => pieces.push((piece, n as usize)),
            }
            at += n;
        }
        Some(pieces)
    }

    /// Whether `len` bytes at offset `off` of the area are the program's
    /// to read, or to write when `write`: every page committed with that
    /// access, by its entry or its state. Unlike [`Self::ext_writable`]
    /// it backs no page, so checking a large buffer before a call takes
    /// no frames (ADR-0210); the access itself backs what it touches.
    pub(crate) fn ext_reachable(&self, off: u64, len: u32, write: bool) -> bool {
        let ext = self.shared.ext_mem.lock_or_recover();
        let Some(end) = off.checked_add(u64::from(len)).filter(|&e| e <= ext.size) else { return false };
        let mut at = off & !(PAGE - 1);
        loop {
            let ok = self.table_entry(pte_at(at)).is_some_and(|entry| {
                let access = pte_access(entry);
                if access.present() { return !write || access.writable(); }
                entry == 0 && ext.pages.access_at(at).is_some_and(|state| state.present() && (!write || state.writable()))
            });
            if !ok { return false; }
            at += PAGE;
            if at >= end { return true; }
        }
    }

    /// Read `len` bytes at offset `off` of the area: only committed pages
    /// (see `ext_translate`). Translated and copied under the page states'
    /// lock, so no free gives a frame back in between.
    pub(crate) fn ext_read_bytes(&self, off: u64, len: usize) -> Option<Vec<u8>> {
        let mut ext = self.shared.ext_mem.lock_or_recover();
        // The range is checked before anything is allocated for it: a
        // length the program gave is no size to ask the host for.
        let pieces = self.ext_pieces(&mut ext, off, len, false)?;
        let mut out = Vec::with_capacity(len);
        for (piece, n) in pieces {
            match piece {
                Piece::Memory(gpa) => out.extend(self.shared.guest_mem.read_bytes_phys(gpa, n)?),
                Piece::Zeros => out.resize(out.len() + n, 0),
            }
        }
        Some(out)
    }

    /// As [`Self::ext_read_bytes`], without the pages no touch has backed
    /// yet: the offset from `off` and the bytes of each part.
    pub(crate) fn ext_touched(&self, off: u64, len: usize) -> Option<Vec<(u64, Vec<u8>)>> {
        let mut ext = self.shared.ext_mem.lock_or_recover();
        let mut at = 0;
        let mut parts = Vec::new();
        for (piece, n) in self.ext_pieces(&mut ext, off, len, false)? {
            if let Piece::Memory(gpa) = piece { parts.push((at, self.shared.guest_mem.read_bytes_phys(gpa, n)?)); }
            at += n as u64;
        }
        Some(parts)
    }

    /// Whether `len` bytes at offset `off` of the area are committed and
    /// writable: an output checked before the call acts (ADR-0193 rule 6),
    /// its pages backed now as the write would back them.
    pub(crate) fn ext_writable(&self, off: u64, len: usize) -> bool {
        let mut ext = self.shared.ext_mem.lock_or_recover();
        self.ext_pieces(&mut ext, off, len, true).is_some_and(|p| p.iter().all(|(piece, _)| matches!(piece, Piece::Memory(_))))
    }

    /// Write `data` at offset `off` of the area: only committed, writable
    /// pages, all of them checked (and backed) before any byte is written
    /// (see [`Self::ext_read_bytes`]).
    #[must_use = "a failed write must fail the call"]
    pub(crate) fn ext_write_bytes(&self, off: u64, data: &[u8]) -> Option<()> {
        let mut ext = self.shared.ext_mem.lock_or_recover();
        let mut done = 0;
        for (piece, n) in self.ext_pieces(&mut ext, off, data.len(), true)? {
            let Piece::Memory(gpa) = piece else { return None };
            self.shared.guest_mem.write_bytes_phys(gpa, &data[done..done + n])?;
            done += n;
        }
        Some(())
    }

    /// One of the area's table or directory entries (Warpine's own read:
    /// no guest address reaches them).
    fn table_entry(&self, at: u64) -> Option<u64> {
        self.shared.guest_mem.read_phys::<u64>(at)
    }

    fn set_table_entry(&self, at: u64, entry: u64) {
        let _ = self.shared.guest_mem.write_phys::<u64>(at, entry);
    }

    /// A page fault's `changes`: each page's entry rewritten, a page
    /// without a frame given one when its access lets it be reached (a
    /// touch: ADR-0210, frames on demand), then each 2 MB they touch
    /// settled. True when a translation went (the caller flushes). Called
    /// with the page states' lock held, as every change here: a table given
    /// back while another change writes into it would lose its entries.
    #[must_use = "a lost translation must be flushed from the TLBs"]
    fn apply_ext_changes(&self, ext: &mut ExtMemory, changes: &[Change<u64>]) -> bool {
        for &(off, access) in changes {
            let entry = self.table_entry(pte_at(off)).unwrap_or(0);
            let frame = if entry != 0 {
                Some(pte_frame(entry))
            } else if access.present() {
                let frame = ext.frames.take();
                if frame.is_some() { ext.gained(off >> LARGE_SHIFT); }
                frame
            } else {
                None
            };
            self.set_table_entry(pte_at(off), frame.map_or(0, |f| process_pte_phys(f, access)));
        }
        let mut lost = false;
        let mut last = None;
        for &(off, access) in changes {
            let chunk = off >> LARGE_SHIFT;
            if last == Some(chunk) { continue; }
            last = Some(chunk);
            lost |= if access.present() { self.settle_reached(ext, chunk) } else { self.settle_chunk(ext, chunk) };
        }
        lost
    }

    /// `DosSetMem`'s changes in spans: the pages of each holding a frame
    /// get their new access (a page keeps its frame through a change of
    /// access: a guard page keeps its memory); a page without one stays
    /// empty until touched. Only the 2 MBs holding frames are walked. True
    /// when a translation went (see `apply_ext_changes`).
    #[must_use = "a lost translation must be flushed from the TLBs"]
    fn apply_ext_spans(&self, ext: &mut ExtMemory, spans: &[Span<u64>]) -> bool {
        let mut lost = false;
        for &(first, n, access) in spans {
            let end = first + n as u64 * PAGE;
            for chunk in ext.chunks_in_use(first, end) {
                for page in pages_of_chunk(chunk, first, end) {
                    let entry = self.table_entry(pte_at(page)).unwrap_or(0);
                    if entry != 0 { self.set_table_entry(pte_at(page), process_pte_phys(pte_frame(entry), access)); }
                }
                lost |= self.settle_chunk(ext, chunk);
            }
        }
        lost
    }

    /// Take the frames of the runs of pages `runs` (first page, count)
    /// from their entries (each entry emptied), walking only the 2 MBs
    /// holding frames: the frames, to be given back once every TLB has
    /// forgotten them, and whether a translation went.
    fn drop_frames(&self, ext: &mut ExtMemory, runs: &[(u64, usize)]) -> (Vec<u32>, bool) {
        let mut frames = Vec::new();
        let (mut lost, mut any) = (false, false);
        for &(first, n) in runs {
            let end = first + n as u64 * PAGE;
            for chunk in ext.chunks_in_use(first, end) {
                for page in pages_of_chunk(chunk, first, end) {
                    let entry = self.table_entry(pte_at(page)).unwrap_or(0);
                    if entry == 0 { continue; }
                    any = true;
                    match frame_of(pte_frame(entry)) {
                        Some(f) => frames.push(f),
                        // Shared memory, whose place goes back by itself.
                        None => ext.shared_pages -= 1,
                    }
                    self.set_table_entry(pte_at(page), 0);
                    ext.lost(chunk);
                }
                lost |= self.settle_chunk(ext, chunk);
            }
        }
        (frames, lost || any)
    }

    /// Give `frames` back: their host memory first (`discard_phys`, runs of
    /// adjacent frames in one region at once; zeroed where that fails), so a frame is zero
    /// when it is handed out again. After every TLB has forgotten them.
    fn release_frames(&self, frames: &mut [u32]) {
        frames.sort_unstable();
        let mut i = 0;
        while i < frames.len() {
            let mut j = i + 1;
            while j < frames.len() && frames[j] == frames[j - 1] + 1 && !starts_region(frame_phys(frames[j])) { j += 1; }
            let (gpa, len) = (frame_phys(frames[i]), (j - i) * PAGE_SIZE as usize);
            if !self.shared.guest_mem.discard_phys(gpa, len) && !self.zero_phys(gpa, len) {
                log::warn!("WE memory past 4 GB: frames at {gpa:#x} freed but neither given back nor zeroed");
            }
            i = j;
        }
    }

    /// Give 2 MB `chunk` of the area the directory entry its page table
    /// calls for: not present while it holds no frame (its table's memory
    /// given back) or none of its pages is present, one large page where
    /// its 512 entries map 2 MB of frames in order with the same rights
    /// (ADR-0203 addendum, hardening), its page table otherwise. True when
    /// a translation went (a large page split, or the table taken out).
    fn settle_chunk(&self, ext: &ExtMemory, chunk: u64) -> bool {
        let held = ext.chunk_frames.contains_key(&chunk);
        let want = if !held { 0 } else {
            let base = chunk << LARGE_SHIFT;
            let Some(entries) = (0..PAGE / 8).map(|i| self.table_entry(pte_at(base + i * PAGE))).collect::<Option<Vec<u64>>>()
            else { return false };
            if entries.iter().any(|&e| pte_access(e).present()) {
                large_pde_for(&entries).unwrap_or_else(|| table_pde(table_at(chunk)))
            } else {
                0
            }
        };
        let Some(now) = self.table_entry(pde_at(chunk)) else { return false };
        if now != want { self.set_table_entry(pde_at(chunk), want); }
        // A 2 MB without frames: its table's memory back to the host, read
        // as zero (no entry, no frame) when it is next used. A table holding
        // frames of pages without access (guard pages) is kept, not present.
        if !held && !self.shared.guest_mem.discard_phys(table_at(chunk), PAGE_SIZE as usize) {
            log::debug!("WE memory past 4 GB: chunk {chunk}'s empty table kept");
        }
        (is_large_pde(now) && !is_large_pde(want)) || (now != 0 && want == 0)
    }

    /// [`Self::settle_chunk`] after a page of 2 MB `chunk` became one the
    /// program reaches: its table is right already when it is in and not
    /// every page has a frame, so the 512 entries are read only for the
    /// first page touched and the last, not for each (round thirty-nine:
    /// touching gigabytes spent its time there).
    fn settle_reached(&self, ext: &ExtMemory, chunk: u64) -> bool {
        let part = ext.chunk_frames.get(&chunk).is_some_and(|&n| u64::from(n) < PAGE / 8);
        if part && self.table_entry(pde_at(chunk)) == Some(table_pde(table_at(chunk))) { return false; }
        self.settle_chunk(ext, chunk)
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

    /// `DosAllocMem` in the reservation area (`cb` bytes with `flag`): the
    /// block's address goes to `place`, which false from frees it again.
    /// Its pages get frames when first touched; committed ones are counted
    /// against the frames now, and a reservation costs none (ADR-0210:
    /// more address space than frames).
    /// `cb` is 64 bits wide: a block of 4 GB or more is one object
    /// (`WrpAllocMem`, ADR-0210 addendum 2026-12-20), `DosAllocMem`'s
    /// `ULONG` its lower range.
    pub(crate) fn ext_alloc_mem(&self, cb: u64, flag: u32, place: impl FnOnce(u64) -> bool) -> u32 {
        // The flags' rules are the 32-bit call's, whatever the size.
        if cb == 0 || !Self::alloc_mem_args_valid(1, flag) { return ERROR_INVALID_PARAMETER; }
        if !self.shared.we_ext.load(Ordering::Acquire) { return ERROR_NOT_ENOUGH_MEMORY; }
        // A size no area holds is no memory, not a wrapped small one.
        let Some(size) = cb.checked_next_multiple_of(PAGE).filter(|&s| s <= self.shared.ext_area.load(Ordering::Acquire)) else {
            return ERROR_NOT_ENOUGH_MEMORY;
        };
        // Its pages commit against the frames: more than there are
        // frames is more than `u32` only when it cannot be given.
        let pages = u32::try_from(size / PAGE).unwrap_or(u32::MAX);
        // The block, its page states and its count in one hold, so a free
        // in between cannot see the one without the others.
        let off = {
            let mut ext = self.shared.ext_mem.lock_or_recover();
            let Some(off) = self.take_block(&mut ext, size, pages, flag) else { return ERROR_NOT_ENOUGH_MEMORY };
            ext.checked("DosAllocMem");
            off
        };
        if !place(area(off)) {
            self.ext_free_mem(off);
            return ERROR_INVALID_PARAMETER;
        }
        log::debug!("  -> allocated past 4 GB at {:#x}", area(off));
        NO_ERROR
    }

    /// A block of `size` bytes, which are `pages` pages, with their states
    /// and their count.
    fn take_block(&self, ext: &mut ExtMemory, size: u64, pages: u32, flag: u32) -> Option<u64> {
        let commit = if flag & PAG_COMMIT != 0 { pages } else { 0 };
        if !self.frames_for(ext, commit) { return None; }
        let off = ext.alloc.alloc(size)?;
        ext.alloc.take_pending();
        ext.committed += commit;
        // No entry to write: a block's pages have no frame until a
        // touch (its last free took every one).
        let _ = ext.pages.allocate_spans(off, size, flag);
        Some(off)
    }

    /// A block of `cb` bytes that is the memory of `fd`, a sealed memfd of
    /// another process's, from `from` on (ADR-0217, stage 5). It counts as
    /// committed, though it has no frames. `None`: the file is not so, or
    /// there is no room.
    pub(crate) fn ext_alloc_shared(&self, cb: u64, fd: &OwnedFd, from: u64) -> Option<SharedBlock> {
        if cb == 0 || !self.shared.we_ext.load(Ordering::Acquire) { return None; }
        let size = cb.checked_next_multiple_of(PAGE)?;
        if from.checked_add(size)? > sealed_size(fd).ok()? { return None; }
        let (pages, len) = (u32::try_from(size / PAGE).ok()?, usize::try_from(size).ok()?);
        let mut ext = self.shared.ext_mem.lock_or_recover();
        if !ext.has_shared {
            let r = self.shared.guest_mem.add_region(WE_SHARED_BASE, WE_SHARED_SIZE)?;
            if let Err(e) = self.vm.register_guest_memory_slot(r.slot, r.base, r.size, r.host_addr()) {
                log::warn!("WE memory past 4 GB: no place for shared memory: {e}");
                return None;
            }
            ext.has_shared = true;
        }
        let place = ext.shared_places.alloc(size)?;
        ext.shared_places.take_pending();
        let gpa = WE_SHARED_BASE + place;
        let block = self.shared.guest_mem.share_phys(gpa, len, fd.as_fd(), from)
            .then(|| self.take_block(&mut ext, size, pages, PAG_COMMIT | PAG_READ | PAG_WRITE)).flatten();
        let Some(off) = block else {
            self.give_place_back(&mut ext, place, size);
            return None;
        };
        let access = ext.pages.access_at(off)?;
        for at in (0..size).step_by(PAGE as usize) {
            self.set_table_entry(pte_at(off + at), process_pte_phys(gpa + at, access));
            ext.gained((off + at) >> LARGE_SHIFT);
        }
        ext.shared_pages += pages;
        // (Nothing was there before: no translation goes.)
        for chunk in off >> LARGE_SHIFT..=(off + size - 1) >> LARGE_SHIFT { let _ = self.settle_chunk(&ext, chunk); }
        ext.checked("shared memory");
        Some(SharedBlock { off, place, size })
    }

    /// Free `block`, which the program may have done already.
    pub(crate) fn ext_free_shared(&self, block: SharedBlock) -> u32 {
        let rc = self.ext_free_mem(block.off);
        // (One of the program's under way may not have come so far.)
        if rc != NO_ERROR { self.flush_tlbs(); }
        let mut ext = self.shared.ext_mem.lock_or_recover();
        self.give_place_back(&mut ext, block.place, block.size);
        rc
    }

    fn give_place_back(&self, ext: &mut ExtMemory, place: u64, size: u64) {
        if self.shared.guest_mem.unshare_phys(WE_SHARED_BASE + place, size as usize) {
            ext.shared_places.free(place);
            ext.shared_places.take_pending();
        } else {
            log::warn!("WE memory past 4 GB: {size:#x} bytes of shared memory are not given back");
        }
    }

    /// `DosFreeMem` of the block at offset `off`: its entries emptied,
    /// every vCPU's TLB flushed, then its frames given back (their host
    /// memory first, `release_frames`), and only then the block free for
    /// another allocation and its pages counted off.
    pub(crate) fn ext_free_mem(&self, off: u64) -> u32 {
        let (mut frames, committed, size) = {
            let mut ext = self.shared.ext_mem.lock_or_recover();
            let Some(size) = ext.alloc.block_size(off) else { return ERROR_INVALID_ADDRESS };
            // Committed pages are counted against the frames: within u32.
            let committed = u32::try_from(ext.pages.committed_pages(off).unwrap_or(0)).unwrap_or(u32::MAX);
            // (A block is no larger than the area, 512 GB at most: its
            // pages are counted in a `usize`.)
            // A second free of the block finds no page states: refused.
            if ext.pages.free_spans(off).is_none() { return ERROR_INVALID_ADDRESS; }
            let (frames, _) = self.drop_frames(&mut ext, &[(off, usize::try_from(size / PAGE).unwrap_or(usize::MAX))]);
            ext.checked("DosFreeMem");
            (frames, committed, size)
        };
        // Flushed whether or not a translation went: the pages go.
        self.flush_tlbs();
        self.release_frames(&mut frames);
        // The stand-ins of its addresses go with it (`we_alias.rs`),
        // before another allocation may take the block.
        self.release_stand_ins_of(area(off), area(off).saturating_add(size));
        let mut ext = self.shared.ext_mem.lock_or_recover();
        ext.frames.free.extend(frames);
        ext.committed -= committed;
        ext.alloc.free(off);
        ext.alloc.take_pending();
        ext.checked("DosFreeMem");
        NO_ERROR
    }

    /// `DosSetMem` on `cb` bytes at offset `off` with `flag`: memory no
    /// block holds is `ERROR_INVALID_ADDRESS`, a range that leaves its block
    /// `ERROR_CROSSES_OBJECT_BOUNDARY`; a commit past the frames
    /// `ERROR_NOT_ENOUGH_MEMORY`. Committed pages get frames when touched;
    /// decommitted ones lose theirs, given back after the flush.
    pub(crate) fn ext_set_mem(&self, off: u64, cb: u64, flag: u32) -> u32 {
        let (mut frames, decommitted, lost, downgrade) = {
            let mut ext = self.shared.ext_mem.lock_or_recover();
            // Committing commits every page of the range, or none of them
            // (`set` refuses a committed one): counted before.
            // More pages than `u32` counts are more than the frames.
            let commit = if flag & PAG_COMMIT != 0 { u32::try_from(pages_spanned(off, cb)).unwrap_or(u32::MAX) } else { 0 };
            // Only a range of a block has no memory, and adds some: any
            // other is `set`'s to refuse.
            if ext.pages.holds(off, cb) && !self.frames_for(&mut ext, commit) { return ERROR_NOT_ENOUGH_MEMORY; }
            let outcome = match ext.pages.set_spans(off, cb, flag) {
                None => return ERROR_INVALID_ADDRESS,
                Some(Err(e)) => return e,
                Some(Ok(o)) => o,
            };
            ext.committed += outcome.committed_count() as u32;
            let lost = self.apply_ext_spans(&mut ext, &outcome.changes);
            let (frames, dropped) = self.drop_frames(&mut ext, &outcome.decommitted);
            ext.checked("DosSetMem");
            (frames, outcome.decommitted_count() as u32, lost || dropped, outcome.downgrade)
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
    /// and flags; memory no block holds is free, up to `cb` (whole pages),
    /// the next block or the area's end. Sizes at 64 bits ([`Self::ext_query_mem_32`]
    /// for `DosQueryMem`'s `ULONG`s).
    pub(crate) fn ext_query_mem(&self, off: u64, cb: u64) -> (u64, u32) {
        let ext = self.shared.ext_mem.lock_or_recover();
        ext.pages.query(off, cb).unwrap_or_else(|| {
            let page = off & !(PAGE - 1);
            let want = cb.checked_next_multiple_of(PAGE).unwrap_or(u64::MAX);
            let end = ext.pages.next_base(off).unwrap_or(ext.size);
            (want.min(end.saturating_sub(page)).max(PAGE), PAG_FREE)
        })
    }

    /// `DosQueryMem`'s answer for the area: [`Self::ext_query_mem`] in a
    /// `ULONG`. `cb` bounds the run, which rounded up to whole pages can
    /// be 4 GB: told as the largest whole pages a `ULONG` holds.
    pub(crate) fn ext_query_mem_32(&self, off: u64, cb: u32) -> (u32, u32) {
        let (size, flags) = self.ext_query_mem(off, u64::from(cb));
        (u32::try_from(size).unwrap_or(!(PAGE_SIZE - 1)), flags)
    }

    /// The bytes of a buffer of `len` at offset `off` within the area;
    /// None for one running past its end.
    fn ext_span(&self, off: u64, len: u32) -> Option<u32> {
        off.checked_add(u64::from(len)).filter(|&end| end <= self.shared.ext_area.load(Ordering::Acquire)).map(|_| len)
    }

    /// A WE program's count place `pcb` (0: none, as for the 32-bit
    /// calls); Err for one Warpine cannot reach.
    fn count_place(&self, pcb: GuestPtr) -> Result<Option<GuestPtr>, u32> {
        if pcb.is_null() { return Ok(None); }
        // Written after the transfer: checked for writing before it.
        if self.read_at::<u32>(pcb).is_none() || !self.output_ok_at(pcb, 4) { return Err(ERROR_INVALID_PARAMETER); }
        Ok(Some(pcb))
    }

    /// Whether handle `hf` is a regular file, which may be read and written
    /// a chunk at a time, on while each comes back whole: a pipe, a stream
    /// (a FIFO or a device, `stream_file`) and the console give what one
    /// read of them would.
    fn chunked(&self, hf: u32) -> bool {
        self.handle_target(hf) == Some(super::doscalls::HandleTarget::File)
            && self.shared.drive_mgr.lock_or_recover().io_target(hf).is_ok_and(|t| t.stream_file().is_none())
    }

    /// The bytes of a `len`-byte write to `hf` handed over at a time: a
    /// chunk, which bounds what the host holds of it while it waits; a
    /// message whole, or of one no pipe takes (`MAX_MESSAGE`) enough to
    /// have it refused.
    fn write_piece(&self, hf: u32, len: u32) -> u32 {
        const TOO_LONG: u32 = super::npipe::MAX_MESSAGE as u32 + 1;
        match self.np_end(hf) {
            Some((end, _)) if end.spec().message_type() => len.min(TOO_LONG),
            _ => IO_CHUNK,
        }
    }

    /// How a chunked read or write ends: a failed chunk after others
    /// counts what those moved (the data is in place) as done, else its
    /// error; the count goes to its place. A chunk whose wait a signal
    /// ended would have the call made again, the chunks before it a second
    /// time with it (round forty-two): it ends short instead.
    fn ext_io_end(&self, rc: u32, done: u32, count_at: Option<GuestPtr>) -> u32 {
        if done > 0 { super::interrupt::keep_result(); }
        let rc = if done > 0 { NO_ERROR } else { rc };
        if rc == NO_ERROR && let Some(at) = count_at && self.write_at::<u32>(at, done).is_none() {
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
    pub(crate) fn ext_read(&self, hf: u32, off: u64, len: u32, pcb: GuestPtr) -> u32 {
        let Some(len) = self.ext_span(off, len) else { return ERROR_INVALID_PARAMETER };
        let count_at = match self.count_place(pcb) { Ok(at) => at, Err(e) => return e };
        let file = self.chunked(hf);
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
                .and_then(|data| self.ext_write_bytes(off + u64::from(done), &data));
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
    /// taken whole; a message in one piece (`write_piece`), the console's
    /// text in pieces of whole characters.
    pub(crate) fn ext_write(&self, hf: u32, off: u64, len: u32, pcb: GuestPtr) -> u32 {
        let Some(len) = self.ext_span(off, len) else { return ERROR_INVALID_PARAMETER };
        let count_at = match self.count_place(pcb) { Ok(at) => at, Err(e) => return e };
        let piece = self.write_piece(hf, len);
        let console = matches!(self.handle_target(hf), Some(super::doscalls::HandleTarget::Console(_)));
        // A file's write is one, whole or not done, whatever its pieces.
        let file = if self.chunked(hf) && len > piece { self.shared.drive_mgr.lock_or_recover().io_target(hf).ok() } else { None };
        let before = file.as_ref().and_then(|f| f.mark());
        let mut done = 0u32;
        let mut rc = NO_ERROR;
        loop {
            let want = (len - done).min(piece);
            let Some(mut data) = self.ext_read_bytes(off + u64::from(done), want as usize) else { rc = ERROR_INVALID_PARAMETER; break };
            if console && done + want < len {
                data.truncate(super::codepage::whole_characters(&data, self.shared.active_codepage.load(Ordering::Relaxed)));
            }
            let want = data.len() as u32;
            match self.write_handle(hf, &data) {
                Ok(n) => {
                    done += n.min(want);
                    if n < want || done == len { break; }
                }
                Err(e) => { rc = e; break; }
            }
        }
        if rc != NO_ERROR && let (Some(file), Some(before)) = (&file, before) {
            file.take_back(before, u64::from(done));
            done = 0;
        }
        self.ext_io_end(rc, done, count_at)
    }

    /// A page fault at offset `off` (a write when `write`, a fetch when
    /// `fetch`): what it means, with a guard taken off; None for memory no
    /// block holds.
    pub(crate) fn ext_fault(&self, off: u64, write: bool, fetch: bool) -> Option<FaultKind> {
        // A touch backs the page (ADR-0210: frames on demand).
        let (kind, lost) = {
            let mut ext = self.shared.ext_mem.lock_or_recover();
            let (kind, changes) = ext.pages.fault(off, write, fetch)?;
            let lost = self.apply_ext_changes(&mut ext, &changes);
            ext.checked("a page fault");
            (kind, lost)
        };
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

    /// A file's memory is the program's at once, and only until it is
    /// freed: its place is another's then.
    #[test]
    fn a_files_memory_is_a_block_of_the_area() {
        use std::os::unix::fs::FileExt;
        let l = we_loader();
        let fd = crate::desktop::pixmap::sealed_memory(5 << 20).unwrap();
        let file = std::fs::File::from(fd.try_clone().unwrap());
        file.write_all_at(b"theirs", 4096).unwrap();
        let b = l.ext_alloc_shared((4 << 20) + 5, &fd, 4096).expect("a block");
        assert_eq!(l.ext_read_bytes(b.off, 7).unwrap(), b"theirs\0");
        assert!(l.ext_write_bytes(b.off + (3 << 20), b"ours").is_some());
        let mut seen = [0; 4];
        file.read_exact_at(&mut seen, 4096 + (3 << 20)).unwrap();
        assert_eq!(&seen, b"ours");
        file.write_all_at(b"late", 4096 + (3 << 20)).unwrap();
        assert_eq!(l.ext_read_bytes(b.off + (3 << 20), 4).unwrap(), b"late", "without a call");
        assert!(l.ext_read_bytes(b.off + (4 << 20) + 4096, 1).is_none(), "past it");
        // Its protection is the program's to change, as any memory's.
        assert_eq!(l.ext_set_mem(b.off, 4096, PAG_READ), NO_ERROR);
        assert!(l.ext_write_bytes(b.off, b"x").is_none() && l.ext_read_bytes(b.off, 1).is_some());
        assert_eq!(l.ext_set_mem(b.off + 4096, 4096, PAG_DECOMMIT), NO_ERROR);
        let state = |l: &crate::loader::Loader| { let e = l.shared.ext_mem.lock_or_recover(); e.check_invariants().unwrap(); (e.shared_pages, e.committed, e.frames.in_use()) };
        assert_eq!(state(&l), (1024, 1024, 0));
        let other = l.ext_alloc_shared(4096, &fd, 0).expect("another");
        assert_ne!(other.place, b.place);
        assert_eq!(l.ext_free_shared(b), NO_ERROR);
        assert_eq!(state(&l), (1, 1, 0));
        assert_eq!(l.shared.guest_mem.read_bytes_phys(WE_SHARED_BASE + b.place, 6).unwrap(), [0; 6], "the file is gone from there");
        assert_eq!(entry(&l, b.off), 0);
        // One the program freed itself.
        assert_eq!(l.ext_free_mem(other.off), NO_ERROR);
        assert_eq!(l.ext_free_shared(other), ERROR_INVALID_ADDRESS);
        assert_eq!(state(&l), (0, 0, 0));
        // What is no such file, or not so long.
        assert!(l.ext_alloc_shared(4096, &fd, 5 << 20).is_none() && l.ext_alloc_shared(6 << 20, &fd, 0).is_none() && l.ext_alloc_shared(0, &fd, 0).is_none());
        assert!(l.ext_alloc_shared(4096, &std::fs::File::open("/dev/null").unwrap().into(), 0).is_none());
        // Ordinary memory is as before.
        let mut at = 0;
        assert_eq!(l.ext_alloc_mem(4096, PAG_COMMIT | RW, |a| { at = a - WE_EXT_AREA; true }), NO_ERROR);
        assert!(l.ext_write_bytes(at, b"x").is_some());
        assert_eq!(state(&l), (0, 1, 1));
    }

    /// `ext_reachable`: a span's pages by their states, for reading and
    /// for writing, at its edges, and without backing any page.
    #[test]
    fn a_span_is_reachable_by_its_pages_states_without_frames() {
        let l = we_loader();
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(0x4000, PAG_COMMIT | RW, |v| { va = v; true }), NO_ERROR);
        let off = l.ext_offset(va).unwrap();
        // Pages: 0 read-write, 1 read-only, 2 decommitted, 3 read-write.
        assert_eq!(l.ext_set_mem(off + 0x1000, 0x1000, PAG_READ), NO_ERROR);
        assert_eq!(l.ext_set_mem(off + 0x2000, 0x1000, PAG_DECOMMIT), NO_ERROR);
        let frames = l.shared.ext_mem.lock_or_recover().frames.in_use();
        for (at, len, read, write) in [
            (0u64, 0x1000u32, true, true), (0, 0, true, true), (0xFFF, 1, true, true), (0x800, 0x800, true, true),
            (0, 0x1001, true, false), (0x1000, 0x1000, true, false), (0x1000, 0, true, false),
            (0, 0x2001, false, false), (0x2000, 1, false, false), (0x2FFF, 2, false, false),
            (0x3000, 0x1000, true, true), (0x3FFF, 1, true, true),
        ] {
            assert_eq!((l.ext_reachable(off + at, len, false), l.ext_reachable(off + at, len, true)), (read, write), "{at:#x} + {len:#x}");
        }
        assert_eq!(l.shared.ext_mem.lock_or_recover().frames.in_use(), frames, "no page backed by the check");
        // Past the area's end, and a length that would wrap.
        let size = l.shared.ext_mem.lock_or_recover().size;
        assert!(!l.ext_reachable(size, 0, false) || l.ext_offset(WE_EXT_AREA + size).is_none());
        assert!(!l.ext_reachable(size - 0x800, 0x1000, false) && !l.ext_reachable(u64::MAX - 4, 8, true));
        // A page a write has backed stays reachable by its entry.
        l.ext_write_bytes(off, b"x").unwrap();
        assert!(l.ext_reachable(off, 0x1000, true) && l.ext_reachable(off, 0x1000, false));
    }

    fn we_loader() -> crate::loader::Loader {
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        assert!(l.enable_we_pool());
        assert!(l.shared.we_ext.load(Ordering::Acquire), "memory past 4 GB with the pool");
        l
    }

    /// A WE process whose host set the area's size.
    fn we_loader_with_area(bytes: u64) -> crate::loader::Loader {
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        l.shared.ext_area.store(bytes, Ordering::Release);
        assert!(l.enable_we_pool());
        l
    }

    /// A WE process whose host set how much memory its frames may take.
    fn we_loader_with_frames(bytes: u64) -> crate::loader::Loader {
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        l.shared.ext_frames.store(bytes, Ordering::Release);
        assert!(l.enable_we_pool());
        l
    }

    /// Every frame has its own guest-physical address and is found by it,
    /// on both sides of each region's start; the tables between the first
    /// region and the added ones are no frames.
    #[test]
    fn frames_and_their_addresses_name_each_other() {
        let last = FIRST_FRAMES + WE_EXT_MORE_REGIONS * MORE_FRAMES - 1;
        for f in [0, 1, FIRST_FRAMES - 1, FIRST_FRAMES, FIRST_FRAMES + 1, FIRST_FRAMES + MORE_FRAMES - 1, FIRST_FRAMES + MORE_FRAMES, last] {
            assert_eq!(frame_of(frame_phys(f)), Some(f), "frame {f}");
        }
        assert_eq!(frame_phys(FIRST_FRAMES - 1) + PAGE, WE_EXT_TABLES);
        assert_eq!(frame_phys(FIRST_FRAMES), WE_EXT_MORE_BASE);
        for no in [WE_EXT_BASE - 1, WE_EXT_TABLES, WE_EXT_PDPT, WE_EXT_MORE_BASE - PAGE, frame_phys(last) + PAGE, u64::MAX] {
            assert_eq!(frame_of(no), None, "{no:#x}");
        }
        assert!(starts_region(WE_EXT_MORE_BASE) && starts_region(WE_EXT_MORE_BASE + WE_EXT_MORE_SIZE));
        assert!(!starts_region(WE_EXT_MORE_BASE + PAGE) && !starts_region(WE_EXT_BASE));
    }

    /// More frames than the first 3 GB (ADR-0210 addendum 2026-12-22):
    /// nothing is added until a commit needs it, a commit adds the regions
    /// it takes and no more, one past the limit none; a call's buffer
    /// whose pages lie in two regions is read and written whole; a free
    /// gives the frames of both back, zero when they are taken again.
    #[test]
    fn a_commit_past_the_first_frames_adds_regions() {
        const GB: u64 = 1 << 30;
        let l = we_loader_with_frames(12 * GB);
        let alloc = |cb: u64, flag: u32| { let mut va = 0; (l.ext_alloc_mem(cb, flag, |v| { va = v; true }), l.ext_offset(va)) };
        let regions = || l.shared.guest_mem.regions().count();
        let state = |f: &dyn Fn(&mut ExtMemory)| f(&mut l.shared.ext_mem.lock_or_recover());
        let before = regions();
        let (rc, small) = alloc(3 * GB, PAG_COMMIT | RW);
        assert_eq!((rc, regions()), (NO_ERROR, before), "the first region holds 3 GB");
        // Reserving adds none; committing by DosSetMem does, one for 4 GB.
        let (rc, big) = alloc(9 * GB + PAGE, RW);
        let big = big.unwrap();
        assert_eq!((rc, regions()), (NO_ERROR, before));
        assert_eq!(l.ext_set_mem(big, 9 * GB + PAGE, PAG_COMMIT | RW), ERROR_NOT_ENOUGH_MEMORY, "a page past the limit");
        assert_eq!(regions(), before, "a refused commit adds nothing");
        // (The limit would hold these 5 GB: the block ends before them.)
        assert_eq!(l.ext_set_mem(big + 5 * GB, 5 * GB, PAG_COMMIT | RW), ERROR_CROSSES_OBJECT_BOUNDARY);
        assert_eq!(regions(), before, "nor does one past its block");
        assert_eq!(l.ext_set_mem(big, PAGE, PAG_COMMIT | RW), NO_ERROR);
        assert_eq!(regions(), before + 1);
        assert_eq!(l.ext_set_mem(big + PAGE, 5 * GB, PAG_COMMIT | RW), NO_ERROR);
        assert_eq!(regions(), before + 2, "8 GB and a page take the second");
        // Two frames short of the first region's end, then of the second's:
        // four pages written at once lie in two regions.
        for end in [FIRST_FRAMES, FIRST_FRAMES + MORE_FRAMES] {
            state(&|ext| ext.frames.next = end - 2);
            let at = big + u64::from(end) * PAGE / 2;
            let data: Vec<u8> = (0..4 * PAGE).map(|i| (i % 253) as u8 + 1).collect();
            assert!(l.ext_write_bytes(at, &data).is_some(), "written over the seam at frame {end}");
            assert_eq!(l.ext_read_bytes(at, data.len()).as_deref(), Some(&data[..]));
            let frames: Vec<Option<u32>> = (0..4).map(|i| frame_of(pte_frame(entry(&l, at + i * PAGE)))).collect();
            assert_eq!(frames, [end - 2, end - 1, end, end + 1].map(Some));
            // Decommitted: the runs of both regions go back to the host.
            assert_eq!(l.ext_set_mem(at, 4 * PAGE, PAG_DECOMMIT), NO_ERROR);
            state(&|ext| assert_eq!(ext.frames.free.len(), 4));
            assert_eq!(l.ext_set_mem(at, 4 * PAGE, PAG_COMMIT | RW), NO_ERROR);
            assert!(l.ext_writable(at, 4 * PAGE as usize));
            assert_eq!(l.ext_read_bytes(at, data.len()), Some(vec![0; data.len()]), "taken again, zero");
            assert_eq!(l.ext_set_mem(at, 4 * PAGE, PAG_DECOMMIT), NO_ERROR);
            // The frames skipped above were never handed out.
            state(&|ext| { ext.frames.free.clear(); ext.frames.next = 0; });
        }
        assert_eq!(l.ext_free_mem(big), NO_ERROR);
        assert_eq!(l.ext_free_mem(small.unwrap()), NO_ERROR);
        state(&|ext| assert_eq!(ext.committed, 0));
        assert_eq!(regions(), before + 2, "a region stays");
    }

    /// KVM refusing a region fails the commit that wanted it and changes
    /// nothing; the next one finds the same region and goes on.
    #[test]
    fn a_region_kvm_refuses_is_tried_again() {
        const GB: u64 = 1 << 30;
        let mut l = we_loader_with_frames(8 * GB);
        let vm = std::sync::Arc::new(crate::loader::vm_backend::mock::RefusingVmBackend::default());
        l.vm = vm.clone();
        let commit = |cb: u64| l.ext_alloc_mem(cb, PAG_COMMIT | RW, |_| true);
        let state = || { let ext = l.shared.ext_mem.lock_or_recover(); (ext.committed, ext.frames.have) };
        vm.refuse.store(true, Ordering::Relaxed);
        assert_eq!(commit(4 * GB), ERROR_NOT_ENOUGH_MEMORY);
        assert_eq!(state(), (0, FIRST_FRAMES));
        assert_eq!(commit(3 * GB), NO_ERROR, "what there is stays usable");
        let regions = l.shared.guest_mem.regions().count();
        vm.refuse.store(false, Ordering::Relaxed);
        assert_eq!(commit(4 * GB), NO_ERROR);
        assert_eq!(state(), (FIRST_FRAMES + MORE_FRAMES, FIRST_FRAMES + MORE_FRAMES));
        assert_eq!(l.shared.guest_mem.regions().count(), regions, "the region mapped before, not a second");
        let slots = vm.slots.lock().unwrap().clone();
        assert!(slots.len() == 2 && slots[0] == slots[1], "asked twice for one slot: {slots:?}");
    }

    /// The limit alone bounds a commit: lower than the first region's
    /// memory, and at the most a host may set every region is added.
    #[test]
    fn the_frames_are_as_many_as_the_host_set() {
        const GB: u64 = 1 << 30;
        let commit = |l: &crate::loader::Loader, cb: u64| l.ext_alloc_mem(cb, PAG_COMMIT | RW, |_| true);
        let l = we_loader_with_frames(GB);
        assert_eq!(commit(&l, GB + PAGE), ERROR_NOT_ENOUGH_MEMORY);
        assert_eq!((commit(&l, GB), commit(&l, PAGE)), (NO_ERROR, ERROR_NOT_ENOUGH_MEMORY));
        // Asked for more than the most: clamped.
        // In the largest area, or its addresses would end first.
        let widest = |mut l: crate::loader::Loader, bits: u8| {
            l.vm = std::sync::Arc::new(crate::loader::vm_backend::mock::NarrowVmBackend(bits));
            l.shared.we_program.store(true, Ordering::Relaxed);
            l.shared.ext_area.store(WE_EXT_AREA_MAX, Ordering::Release);
            l.shared.ext_frames.store(1 << 40, Ordering::Release);
            assert!(l.enable_we_pool());
            l
        };
        let l = widest(crate::loader::Loader::new_mock(), 48);
        assert_eq!(l.shared.ext_frames.load(Ordering::Acquire), WE_EXT_FRAMES_MAX);
        assert_eq!((commit(&l, WE_EXT_FRAMES_MAX), commit(&l, PAGE)), (NO_ERROR, ERROR_NOT_ENOUGH_MEMORY));
        assert_eq!(l.we_phys_bits(), 40);
        assert!(l.shared.guest_mem.region_end_phys(WE_EXT_MORE_BASE + WE_EXT_FRAMES_MAX - 4 * GB).is_some());
        // As far as the machine's physical addresses go (ADR-0242).
        let l = widest(crate::loader::Loader::new_mock(), 37);
        assert_eq!(l.shared.ext_frames.load(Ordering::Acquire), 115 * GB, "3 GB, and 28 regions from 16 GB to 128");
        assert_eq!(commit(&l, 115 * GB + PAGE), ERROR_NOT_ENOUGH_MEMORY);
        assert_eq!((commit(&l, 115 * GB), commit(&l, PAGE)), (NO_ERROR, ERROR_NOT_ENOUGH_MEMORY));
        assert_eq!(l.we_phys_bits(), 37);
        // Without memory past 4 GB nothing needs a width, whatever is set.
        let l = crate::loader::Loader::new_mock();
        l.shared.we_program.store(true, Ordering::Relaxed);
        l.shared.ext_frames.store(1 << 40, Ordering::Release);
        assert!(l.enable_we_high_memory(crate::loader::paging::HighMemory::Pool));
        assert_eq!(l.we_phys_bits(), PHYS_BITS_UNNAMED);
    }

    /// The limit at each address width, and the width a limit needs
    /// (ADR-0242): what fits in a width needs no wider one.
    #[test]
    fn frames_and_address_widths_agree() {
        const GB: u64 = 1 << 30;
        assert_eq!(frames_within(32), 3 * GB, "no room for a region");
        assert_eq!(frames_within(36), 51 * GB);
        assert_eq!(frames_within(37), 115 * GB);
        assert_eq!(frames_within(39), 499 * GB);
        for wide in [40, 46, 48, 52, 64, 255] { assert_eq!(frames_within(wide), 515 * GB, "{wide} bits: every region"); }
        assert_eq!(phys_bits_for(0), 36);
        assert_eq!((phys_bits_for(48 * GB), phys_bits_for(51 * GB)), (36, 36), "as before: no width named");
        assert_eq!((phys_bits_for(51 * GB + 1), phys_bits_for(52 * GB)), (37, 37));
        assert_eq!(phys_bits_for(WE_EXT_FRAMES_MAX), 40);
        for bits in 36..=40 {
            let most = frames_within(bits);
            assert!(phys_bits_for(most) <= bits, "{bits} bits hold what they give");
        }
    }

    /// The area's size is the host's setting (ADR-0210 addendum): a small
    /// one names and maps no more than its gigabytes and reserves no more;
    /// the largest, the whole PML4 entry, reserves hundreds of gigabytes,
    /// its last page committed and written through the last table; a size
    /// out of range is clamped, to whole gigabytes.
    #[test]
    fn the_area_is_as_large_as_the_host_set() {
        const GB: u64 = 1 << 30;
        let reserve = |l: &crate::loader::Loader, cb: u32| { let mut va = 0; (l.ext_alloc_mem(u64::from(cb), RW, |v| { va = v; true }), va) };
        let upper = |l: &crate::loader::Loader, k: u64| l.table_entry(WE_EXT_PDPT + 8 * k).unwrap();
        // 2 GB: two directories, offsets below 2 GB.
        let l = we_loader_with_area(2 * GB);
        assert_eq!((l.ext_offset(WE_EXT_AREA + 2 * GB - 1), l.ext_offset(WE_EXT_AREA + 2 * GB)), (Some(2 * GB - 1), None));
        assert!(upper(&l, 1) != 0 && upper(&l, 2) == 0, "nothing mapped past it");
        assert_eq!(reserve(&l, 0x6000_0000).0, NO_ERROR);
        assert_eq!(reserve(&l, 0x6000_0000).0, ERROR_NOT_ENOUGH_MEMORY, "3 GB do not fit in 2");
        assert!(write_u32(&l, 2 * GB - 2, 0).is_none(), "past its end");
        assert_eq!(l.ext_query_mem(2 * GB - 0x1000, 0x10000), (0x1000, PAG_FREE), "free up to its end");
        assert!(l.shared.ext_mem.lock().unwrap().check_invariants().is_ok());
        // 512 GB: every directory, 127 blocks of nearly 4 GB reserved.
        let l = we_loader_with_area(WE_EXT_AREA_MAX);
        assert!(upper(&l, 511) != 0);
        let mut last = 0;
        for _ in 0..127 {
            let (rc, va) = reserve(&l, 0xFFFF_0000);
            assert_eq!(rc, NO_ERROR);
            last = va;
        }
        let off = l.ext_offset(last).unwrap();
        assert!(off >= 500 * GB, "{off:#x}");
        let end = off + 0xFFFF_0000 - PAGE;
        assert_eq!(l.ext_set_mem(end, 0x1000, PAG_COMMIT | RW), NO_ERROR);
        assert!(write_u32(&l, end + 0xFFC, 0x5A5A_5A5A).is_some());
        assert_eq!(read_u32(&l, end + 0xFFC), Some(0x5A5A_5A5A));
        assert!(pte_at(end) < WE_EXT_DIRS, "its entry within the tables");
        assert!(l.shared.ext_mem.lock().unwrap().check_invariants().is_ok());
        // Out of range, or no whole gigabytes.
        for (set, got) in [(0, GB), (GB + 5, GB), (u64::MAX, WE_EXT_AREA_MAX), (3 * GB + GB / 2, 3 * GB)] {
            let l = we_loader_with_area(set);
            assert_eq!(l.shared.ext_area.load(Ordering::Acquire), got, "{set:#x}");
            assert_eq!(l.ext_offset(WE_EXT_AREA + got), None);
            assert_eq!(l.ext_offset(WE_EXT_AREA + got - 1), Some(got - 1));
        }
    }

    fn read_u32(l: &crate::loader::Loader, off: u64) -> Option<u32> {
        l.ext_read_bytes(off, 4).map(|b| u32::from_le_bytes(b[..4].try_into().unwrap()))
    }

    fn write_u32(l: &crate::loader::Loader, off: u64, v: u32) -> Option<()> {
        l.ext_write_bytes(off, &v.to_le_bytes())
    }

    fn entry(l: &crate::loader::Loader, off: u64) -> u64 {
        l.table_entry(pte_at(off)).unwrap()
    }

    /// A committed 2 MB, aligned, is one large page; a guard page or a
    /// change of rights inside it splits it back into its table, a free
    /// too; 4 KB entries stay written below it throughout.
    #[test]
    fn whole_2_mb_runs_are_large_pages() {
        let l = we_loader();
        let pde = |chunk: u64| l.table_entry(pde_at(chunk)).unwrap();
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
        assert!(l.guest_read_phys::<u32>(frame_phys(0)).is_none() && l.guest_write_bytes_phys(frame_phys(0), &[1]).is_none());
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
        l.shared.ext_mem.lock_or_recover().committed = FIRST_FRAMES - 1;
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | RW, |_| true), ERROR_NOT_ENOUGH_MEMORY);
        assert_eq!(l.ext_alloc_mem(0x2000, RW, |v| { va = v; true }), NO_ERROR, "reserving costs no frame");
        let off = l.ext_offset(va).unwrap();
        assert_eq!(l.ext_set_mem(off, 0x2000, PAG_COMMIT | RW), ERROR_NOT_ENOUGH_MEMORY);
        assert_eq!(l.ext_set_mem(off, 0x1000, PAG_COMMIT | RW), NO_ERROR, "the last frame");
        assert_eq!(l.ext_free_mem(off), NO_ERROR);
        assert_eq!(l.shared.ext_mem.lock_or_recover().committed, FIRST_FRAMES - 1);
        l.shared.ext_mem.lock_or_recover().committed = 0;
    }

    /// The reservation area (ADR-0210 stage 5): sixty gigabytes reserved
    /// in blocks of 4 GB, more than the frames, cost a few runs of page
    /// states; a commit of 2 GB in one call and its free walk only the
    /// 2 MBs holding frames; a page touched in each block takes one frame.
    #[test]
    fn gigabytes_reserved_cost_what_they_touch() {
        let l = we_loader();
        const BLOCK: u32 = 0xFFFF_0000;
        let mut blocks = Vec::new();
        for _ in 0..15 {
            let mut va = 0u64;
            assert_eq!(l.ext_alloc_mem(u64::from(BLOCK), RW, |v| { va = v; true }), NO_ERROR);
            blocks.push(l.ext_offset(va).unwrap());
        }
        assert!(blocks.iter().any(|&b| b > 0x8_0000_0000), "past 32 GB of the area");
        let start = std::time::Instant::now();
        for &b in &blocks {
            assert_eq!(l.ext_set_mem(b + 0x1234_5000, 0x1000, PAG_COMMIT | RW), NO_ERROR);
            assert!(write_u32(&l, b + 0x1234_5ABC, 7).is_some());
        }
        // 2 GB committed in one call, then given up again.
        assert_eq!(l.ext_set_mem(blocks[3] + 0x4000_0000, 0x8000_0000, PAG_COMMIT | RW), NO_ERROR);
        assert!(write_u32(&l, blocks[3] + 0xBFFF_FFF0, 9).is_some());
        {
            let ext = l.shared.ext_mem.lock_or_recover();
            assert_eq!(ext.frames.in_use(), 16, "a frame a page touched");
            assert_eq!(ext.committed, 15 + 0x8_0000, "every page committed counted");
            assert!(ext.pages.runs_total() < 60, "{} runs", ext.pages.runs_total());
        }
        assert_eq!(l.ext_set_mem(blocks[3] + 0x4000_0000, 0x8000_0000, PAG_DECOMMIT), NO_ERROR);
        for &b in &blocks { assert_eq!(l.ext_free_mem(b), NO_ERROR); }
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
        let ext = l.shared.ext_mem.lock_or_recover();
        assert_eq!((ext.frames.in_use(), ext.committed, ext.chunk_frames.len()), (0, 0, 0), "all back");
    }

    /// `--gdb` reads the area through its entries: a touched page's
    /// bytes, an untouched committed page as zeros, stopping at a reserved
    /// one; it writes pages holding frames, a read-only one too, and
    /// refuses a page without one, writing nothing.
    #[test]
    fn the_debugger_reaches_the_area_through_its_entries() {
        let l = we_loader();
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(0x3000, RW, |v| { va = v; true }), NO_ERROR);
        let off = area_offset(&l.shared, va).unwrap();
        assert_eq!(area_offset(&l.shared, va - WE_EXT_AREA), None, "below the area");
        assert_eq!(l.ext_set_mem(off, 0x2000, PAG_COMMIT | RW), NO_ERROR);
        assert!(l.ext_write_bytes(off + 0xFFC, b"abcdefgh").is_some(), "across into the second page");
        assert_eq!(l.ext_set_mem(off + 0x1000, 0x1000, PAG_READ), NO_ERROR);
        let mut buf = [0xEEu8; 0x3000];
        assert_eq!(debugger_read(&l.shared, off, &mut buf), 0x2000, "two committed pages, then a reserved one");
        assert_eq!(&buf[0xFFC..0x1004], b"abcdefgh");
        assert!(buf[..0xFFC].iter().all(|&b| b == 0));
        assert!(debugger_write(&l.shared, off + 0x1000, b"XY"), "a read-only page with a frame");
        assert_eq!(read_u32(&l, off + 0x1000), Some(u32::from_le_bytes(*b"XYgh")));
        assert!(!debugger_write(&l.shared, off + 0x1FFE, b"1234"), "into the reserved page");
        assert_eq!(read_u32(&l, off + 0x1FFC), Some(0), "nothing written");
        assert_eq!(l.ext_free_mem(off), NO_ERROR);
        assert_eq!(debugger_read(&l.shared, off, &mut buf), 0, "freed");
    }

    /// Two threads touching one page past 4 GB at once: one takes its
    /// frame, the other finds the entry written and runs again (ADR-0210,
    /// the page states' lock).
    #[test]
    fn two_threads_touching_one_page_take_one_frame() {
        let l = we_loader();
        let mut va = 0u64;
        assert_eq!(l.ext_alloc_mem(0x10_0000, PAG_COMMIT | RW, |v| { va = v; true }), NO_ERROR);
        let off = l.ext_offset(va).unwrap();
        for round in 0..20u64 {
            let page = off + round * PAGE;
            let kinds: Vec<_> = std::thread::scope(|scope| {
                let ts: Vec<_> = (0..2).map(|_| scope.spawn(|| l.ext_fault(page, true, false))).collect();
                ts.into_iter().map(|t| t.join().unwrap()).collect()
            });
            assert_eq!(kinds, vec![Some(FaultKind::Retry); 2]);
        }
        assert_eq!(l.shared.ext_mem.lock_or_recover().frames.in_use(), 20, "one frame a page");
        assert_eq!(l.ext_free_mem(off), NO_ERROR);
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

    /// The reservation area (ADR-0210 stage 5): offsets inside it, nothing
    /// before, past its end or without the region; its tables, directories
    /// and PDPT in the slot past the frames, which no guest address maps,
    /// every directory entry starting not present.
    #[test]
    fn the_reservation_area_names_its_offsets() {
        let l = crate::loader::Loader::new_mock();
        assert_eq!(l.ext_offset(WE_EXT_AREA), None, "no region yet");
        let l = we_loader();
        assert_eq!(l.ext_offset(WE_EXT_AREA), Some(0));
        assert_eq!(l.ext_offset(WE_EXT_AREA + 0x9_1234_5678), Some(0x9_1234_5678), "past 4 GB of offsets");
        assert_eq!(l.ext_offset(WE_EXT_AREA - 1), None);
        assert_eq!(l.ext_offset(WE_EXT_AREA + WE_EXT_AREA_DEFAULT), None, "past its end");
        const { assert!(WE_EXT_AREA_DEFAULT > WE_EXT_SIZE as u64, "more address space than frames") };
        // Its tables, directories and PDPT: in the slot past the frames.
        assert_eq!(pte_at(0), WE_EXT_BASE + u64::from(WE_EXT_SIZE));
        assert_eq!(pte_at(WE_EXT_AREA_MAX - PAGE) + 8, WE_EXT_DIRS, "the directories follow the largest area's tables");
        assert_eq!(WE_EXT_DIRS + u64::from(WE_EXT_DIRECTORIES) * PAGE, WE_EXT_PDPT, "the PDPT follows them");
        assert!(WE_EXT_PDPT + PAGE <= WE_EXT_TABLES + u64::from(WE_EXT_TABLES_SIZE));
        assert_eq!(WE_POOL_ALLOC_END, WE_POOL_DIRS);
        // The PDPT leads to the directories, one a gigabyte.
        let upper = |k: u64| l.table_entry(WE_EXT_PDPT + 8 * k).unwrap();
        assert_eq!(pte_frame(upper(0)), WE_EXT_DIRS);
        assert_eq!(pte_frame(upper(63)), WE_EXT_DIRS + 63 * PAGE);
        assert_eq!(upper(64), 0, "past the area");
        // No guest address reaches them: the 64-bit accessors refuse them.
        assert!(l.guest_write_phys::<u64>(WE_EXT_TABLES, 7).is_none(), "no call writes them");
        assert!(l.guest_read_phys::<u64>(WE_EXT_DIRS).is_none(), "nor reads them");
        assert!(l.guest_read_phys::<u64>(WE_EXT_PDPT).is_none());
        // Every directory entry starts not present: no table in use yet.
        assert!((0..WE_EXT_AREA_DEFAULT >> LARGE_SHIFT).all(|c| l.table_entry(pde_at(c)) == Some(0)));
    }

    /// One block of 6 GB (ADR-0210 addendum 2026-12-20): pages committed
    /// at both ends, its runs told at 64 bits, what cannot be given
    /// refused, and a free stretch told up to the next block.
    #[test]
    fn an_object_of_more_than_4_gb_is_one_block() {
        const GB: u64 = 1 << 30;
        let l = we_loader();
        let mut va = 0u64;
        // 6 GB reserved: address space, twice the frames, no frame taken.
        assert_eq!(l.ext_alloc_mem(6 * GB + 1, RW, |v| { va = v; true }), NO_ERROR);
        let off = l.ext_offset(va).unwrap();
        assert_eq!(l.ext_query_mem(off, u64::MAX), (6 * GB + PAGE, RW | PAG_BASE), "one run, told whole at 64 bits");
        assert_eq!(l.ext_query_mem(off, 5 * GB), (5 * GB, RW | PAG_BASE), "at most what was asked about");
        assert_eq!(l.ext_query_mem_32(off, u32::MAX), (!(PAGE_SIZE - 1), RW | PAG_BASE), "DosQueryMem: bounded by its ULONG");
        assert_eq!(l.shared.ext_mem.lock_or_recover().frames.in_use(), 0);
        // A page committed at each end, the last past 4 GB of the block.
        let last = off + 6 * GB;
        assert_eq!(l.ext_set_mem(off, PAGE, PAG_COMMIT | RW), NO_ERROR);
        assert_eq!(l.ext_set_mem(last, PAGE, PAG_COMMIT | RW), NO_ERROR);
        assert!(write_u32(&l, off, 0x1111).is_some() && write_u32(&l, last + PAGE - 4, 0x2222).is_some());
        assert_eq!((read_u32(&l, off), read_u32(&l, last + PAGE - 4)), (Some(0x1111), Some(0x2222)));
        assert!(read_u32(&l, off + 3 * GB).is_none(), "reserved in between");
        assert_eq!(l.shared.ext_mem.lock_or_recover().frames.in_use(), 2, "two frames for 6 GB");
        assert_eq!(l.ext_query_mem(off, u64::MAX), (PAGE, PAG_COMMIT | RW | PAG_BASE));
        assert_eq!(l.ext_query_mem(off + PAGE, u64::MAX), (6 * GB - PAGE, RW), "the reserved run between, past 4 GB");
        // A change over more than 4 GB at once: committed runs cannot be
        // committed again, the reserved middle can change its access.
        assert_eq!(l.ext_set_mem(off, 2 * PAGE, PAG_COMMIT | RW), ERROR_ACCESS_DENIED, "one of the two is committed");
        assert_eq!(l.ext_set_mem(off + PAGE, 6 * GB - PAGE, PAG_COMMIT | RW), ERROR_NOT_ENOUGH_MEMORY, "more pages than frames");
        assert_eq!(l.ext_set_mem(off + PAGE, 5 * GB, PAG_READ), ERROR_ACCESS_DENIED, "5 GB of reserved pages: no access to change");
        assert_eq!(l.ext_set_mem(off, 6 * GB + 2 * PAGE, PAG_READ), ERROR_CROSSES_OBJECT_BOUNDARY, "past the block's end");
        assert_eq!(l.ext_set_mem(off, u64::MAX, PAG_READ), ERROR_CROSSES_OBJECT_BOUNDARY, "a length that wraps");
        // ... and a commit of such a range is no block's first, not a
        // lack of memory (the review of round thirty-three).
        for cb in [6 * GB + 2 * PAGE, 7 * GB, u64::MAX, 0] {
            assert_eq!(l.ext_set_mem(off, cb, PAG_COMMIT | RW), l.ext_set_mem(off, cb, PAG_READ), "{cb:#x}: as without the commit");
        }
        assert_eq!(l.ext_set_mem(off, 7 * GB, PAG_COMMIT | RW), ERROR_CROSSES_OBJECT_BOUNDARY);
        // A free stretch ends where the next block starts: freed between
        // two blocks, it is told up to the second, not to the area's end.
        let (mut b, mut c) = (0u64, 0u64);
        assert_eq!(l.ext_alloc_mem(5 * GB, RW, |v| { b = v; true }), NO_ERROR);
        assert_eq!(l.ext_alloc_mem(PAGE, RW, |v| { c = v; true }), NO_ERROR);
        let (b, c) = (l.ext_offset(b).unwrap(), l.ext_offset(c).unwrap());
        assert_eq!(l.ext_free_mem(b), NO_ERROR);
        if c > b {
            assert_eq!(l.ext_query_mem(b, u64::MAX), (c - b, PAG_FREE), "up to the next block");
            assert_eq!(l.ext_query_mem(b + PAGE + 1, u64::MAX), (c - b - PAGE, PAG_FREE));
        }
        assert_eq!(l.ext_query_mem(b, 2 * PAGE), (2 * PAGE, PAG_FREE), "or what was asked about");
        let size = l.shared.ext_mem.lock_or_recover().size;
        assert_eq!(l.ext_query_mem(c + PAGE, u64::MAX).1, PAG_FREE);
        assert!(l.ext_query_mem(c + PAGE, u64::MAX).0 <= size - c - PAGE, "the last stretch ends with the area");
        assert_eq!(l.ext_free_mem(c), NO_ERROR);
        // Sizes the area cannot hold are no memory, never a wrapped one.
        for cb in [WE_EXT_AREA_DEFAULT + 1, u64::MAX, u64::MAX - PAGE + 2] {
            assert_eq!(l.ext_alloc_mem(cb, RW, |_| true), ERROR_NOT_ENOUGH_MEMORY, "{cb:#x}");
        }
        assert_eq!(l.ext_alloc_mem(5 * GB, PAG_COMMIT | RW, |_| true), ERROR_NOT_ENOUGH_MEMORY, "5 GB committed: more than the frames");
        assert_eq!(l.ext_free_mem(off), NO_ERROR);
        let ext = l.shared.ext_mem.lock_or_recover();
        assert_eq!((ext.frames.in_use(), ext.committed), (0, 0), "its frames and its count given back");
        ext.check_invariants().unwrap();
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
        assert!(got >= WE_EXT_AREA, "{got:#x}");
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
        assert!(write_u32(&l, WE_EXT_AREA_DEFAULT - 2, 0).is_none(), "past the region's end");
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
        assert!(l.shared.guest_mem.discard_phys(frame_phys(0), 0x4000), "a region's pages can be given back");
        assert!(!l.shared.guest_mem.discard_phys(0x10_0000, 0x1000), "never the low memory");
        assert!(!l.shared.guest_mem.discard_phys(frame_phys(0) + 8, 0x1000), "page aligned only");
        // A place that cannot be written frees the block.
        assert_eq!(l.ext_alloc_mem(0x1000, PAG_COMMIT | RW, |_| false), ERROR_INVALID_PARAMETER);
        assert_eq!(l.ext_alloc_mem(0, PAG_COMMIT | RW, |_| true), ERROR_INVALID_PARAMETER);
        assert_eq!(l.ext_alloc_mem(u64::from(WE_EXT_SIZE + PAGE_SIZE), PAG_COMMIT | RW, |_| true), ERROR_NOT_ENOUGH_MEMORY, "more than the frames committed");
        assert_eq!(l.ext_alloc_mem(u64::from(WE_EXT_SIZE + PAGE_SIZE), RW, |va| { got = va; true }), NO_ERROR, "but reserved");
        assert_eq!(l.ext_free_mem(l.ext_offset(got).unwrap()), NO_ERROR);
    }

    /// `DosWrite` from memory past 4 GB into a pipe and `DosRead` back into
    /// another block there, past one chunk (the write whole, the read as a
    /// pipe gives it, one chunk a call), the counts in places past 4 GB
    /// too; a buffer running past the region's end refused.
    #[test]
    fn reads_and_writes_reach_buffers_past_4_gb() {
        let l = we_loader();
        assert_eq!(l.dos_create_pipe(0x4500, 0x4504, 0), NO_ERROR);
        let (hr, hw) = (l.guest_read::<u32>(0x4500).unwrap(), l.guest_read::<u32>(0x4504).unwrap());
        let len = IO_CHUNK + 0x100;
        let mut src = 0u64;
        assert_eq!(l.ext_alloc_mem(u64::from(len), PAG_COMMIT | RW, |va| { src = va; true }), NO_ERROR);
        let mut dst = 0u64;
        assert_eq!(l.ext_alloc_mem(u64::from(len + 0x1000), PAG_COMMIT | RW, |va| { dst = va; true }), NO_ERROR);
        let (so, dof) = (l.ext_offset(src).unwrap(), l.ext_offset(dst).unwrap());
        let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        assert!(l.ext_write_bytes(so, &data).is_some());
        // The counts' place: past 4 GB as well, at the destination's end.
        let count = dst + u64::from(len);
        let writer = std::thread::scope(|scope| {
            let w = scope.spawn(|| l.ext_write(hw, so, len, GuestPtr::wide(count + 4)));
            let mut got = Vec::new();
            while got.len() < len as usize {
                assert_eq!(l.ext_read(hr, dof + got.len() as u64, len - got.len() as u32, GuestPtr::wide(count)), NO_ERROR);
                let n = read_u32(&l, dof + u64::from(len)).unwrap();
                assert!(n > 0 && n <= IO_CHUNK, "{n}");
                got.extend(l.ext_read_bytes(dof + got.len() as u64, n as usize).unwrap());
            }
            assert_eq!(got, data);
            w.join().unwrap()
        });
        assert_eq!(writer, NO_ERROR);
        assert_eq!(read_u32(&l, dof + u64::from(len) + 4), Some(len), "the write's count, whole");
        assert!(!l.chunked(hw) && !l.chunked(1), "one read of a stream is one chunk");
        assert_eq!(l.ext_read(hr, WE_EXT_AREA_DEFAULT - 0x10, 0x20, GuestPtr::wide(0)), ERROR_INVALID_PARAMETER, "past the region's end");
        assert_eq!(l.ext_write(hw, WE_EXT_AREA_DEFAULT - 0x10, 0x20, GuestPtr::wide(0)), ERROR_INVALID_PARAMETER);
        assert_eq!(l.ext_read(hr, dof, 0x10, GuestPtr::wide(0x8000_0000_0000)), ERROR_INVALID_PARAMETER, "a count's place nobody can reach");
    }

    /// A write whose first chunk the pipe took and whose next waits when
    /// the thread is told to stop ends short with that chunk's count: the
    /// call is not made again, which would send the chunk twice.
    #[test]
    fn an_interrupted_write_counts_the_chunks_that_went() {
        use crate::loader::interrupt::{begin_call, end_call};
        use crate::loader::threads::ThreadMemory;
        use std::os::fd::AsRawFd;
        let l = we_loader();
        assert_eq!(l.dos_create_pipe(0x4500, 0x4504, 0), NO_ERROR);
        let (hr, hw) = (l.guest_read::<u32>(0x4500).unwrap(), l.guest_read::<u32>(0x4504).unwrap());
        let file = l.shared.handle_mgr.lock_or_recover().host_file(hw).unwrap();
        // SAFETY: fcntl on a descriptor this test holds.
        let room = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETPIPE_SZ, IO_CHUNK as libc::c_int) };
        assert_eq!(room, IO_CHUNK as libc::c_int, "a pipe with room for one chunk");
        let mut src = 0u64;
        assert_eq!(l.ext_alloc_mem(u64::from(2 * IO_CHUNK), PAG_COMMIT | RW, |va| { src = va; true }), NO_ERROR);
        let so = l.ext_offset(src).unwrap();
        l.shared.threads.table.lock_or_recover().start(2, ThreadMemory { stack: 0x1000, tib: 0x2000, paging: 0 });
        assert_eq!(l.dos_kill_thread(1, 2), NO_ERROR);
        begin_call(2, false);
        assert_eq!(l.ext_write(hw, so, 2 * IO_CHUNK - 8, GuestPtr::narrow(0x4508)), NO_ERROR);
        assert!(!end_call(), "not made again");
        assert_eq!(l.guest_read::<u32>(0x4508), Some(IO_CHUNK));
        // With nothing written the call is made again, as at 32 bits.
        begin_call(2, false);
        assert_eq!(l.ext_write(hw, so, IO_CHUNK, GuestPtr::narrow(0x4508)), ERROR_INTERRUPT);
        assert!(end_call(), "made again");
        assert_eq!(l.dos_close(hr), NO_ERROR);
    }
}
