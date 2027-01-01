// SPDX-License-Identifier: GPL-3.0-or-later
//
// Guest physical memory — sole access point for reads and writes into the
// KVM guest address space.  All operations are bounds-checked.  No other
// module may hold a raw `*mut u8` pointer into guest memory or perform direct
// pointer arithmetic on it outside of this file.

use std::ptr;
use super::MutexExt;
use super::constants::{WE_POOL_BASE, WE_POOL_SIZE};

// ── The thread-local page ─────────────────────────────────────────────────────

thread_local! {
    /// The guest thread-local page of the guest thread this host thread
    /// runs (`paging.rs`); 0 for none. Host accesses that lie inside the
    /// page at `TLM_PAGE` go there, as the guest's own do through its page
    /// tables.
    static TLM_BACKING: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Make this host thread's accesses to the thread-local page go to `page`
/// (0: to `TLM_PAGE` itself). Set by the vCPU thread before it runs.
pub fn set_thread_tlm_backing(page: u32) {
    TLM_BACKING.with(|b| b.set(page));
}

/// This host thread's thread-local page (0: none, the guest thread runs
/// unpaged).
pub fn thread_tlm_backing() -> u32 {
    TLM_BACKING.with(|b| b.get())
}

thread_local! {
    /// The TIB of the guest thread this host thread runs (0: none known):
    /// what `DosGetInfoBlocks` returns, and the page its tables' FS window
    /// shows (`paging.rs`, ADR-0110).
    static THREAD_TIB: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Record the TIB of the guest thread this host thread runs. Set by the
/// vCPU thread before it runs.
pub fn set_thread_tib(tib: u32) {
    THREAD_TIB.with(|t| t.set(tib));
}

/// The TIB of the guest thread this host thread runs (0: none known).
pub fn thread_tib() -> u32 {
    THREAD_TIB.with(|t| t.get())
}

/// The guest-physical address of an access of `len` bytes at `offset`: an
/// access wholly inside the thread-local page goes to this thread's own
/// page. One that only overlaps it is left as it is (unverified: the
/// guest's own access would cross into the next page).
fn tlm_translate(offset: u32, len: usize) -> u32 {
    use super::constants::{TLM_PAGE, PAGE_SIZE};
    let backing = TLM_BACKING.with(|b| b.get());
    match offset.checked_sub(TLM_PAGE) {
        // Saturating: a backing page near the top of the 32-bit space must
        // not wrap around to low memory (the bounds check that follows
        // then refuses it).
        Some(inside) if backing != 0 && (inside as usize).saturating_add(len) <= PAGE_SIZE as usize
            => backing.saturating_add(inside),
        _ => offset,
    }
}

// ── Warpine's protected memory ────────────────────────────────────────────────

/// Whether `len` bytes at the guest-physical `offset` touch Warpine's
/// protected memory (ADR-0113): the GDT, IDT and exception stubs (the
/// system area below the TIB), the API thunks, the process tables, the
/// paging arena, both parts (page tables, TSSs, ring-0 stacks), and the
/// threads' PDPTs (ADR-0131). A guest at ring 3 cannot write them itself, and Warpine
/// does not write them on its behalf: every write through a guest-given
/// pointer goes through the checked paths, and only Warpine's own setup
/// uses the `*_system` ones. The address is the one given, before the
/// thread-local page is translated: `TLM_PAGE` stays writable, its backing
/// page in the arena does not.
///
/// The first page counts as protected: the low 64 KB are no program's
/// (`paging.rs`), so a NULL pointer, or a field of a structure at NULL, has no
/// memory at it. No bytes at NULL (a count of 0) are no access.
pub fn protected(offset: u32, len: usize) -> bool {
    use super::constants::{MAGIC_API_BASE, PAGE_SIZE, PAGING_HIGH_BASE, SHARED_ARENA_BASE, STUB_AREA_SIZE, SYSTEM_AREA_BASE, TIB_BASE};
    use super::paging::{PAGING_ARENA_BASE, PAGING_ARENA_END, PAGING_EXTRA_END, PROCESS_TABLES};
    let start = u64::from(offset);
    let end = start + len.max(1) as u64;
    let overlaps = |lo: u32, hi: u32| start < u64::from(hi) && end > u64::from(lo);
    (len > 0 && offset < PAGE_SIZE) || overlaps(SYSTEM_AREA_BASE, TIB_BASE) || overlaps(PAGING_ARENA_BASE, PAGING_ARENA_END)
        || overlaps(MAGIC_API_BASE as u32, MAGIC_API_BASE as u32 + STUB_AREA_SIZE)
        || overlaps(PROCESS_TABLES, PAGING_EXTRA_END) || overlaps(PAGING_HIGH_BASE, SHARED_ARENA_BASE)
        // A WE process's pool tables (ADR-0187) and those of its memory
        // past 4 GB (ADR-0203 addendum), at the pool's top.
        || overlaps(super::constants::WE_POOL_ALLOC_END, super::constants::WE_POOL_END)
}

// ── GuestMemory ───────────────────────────────────────────────────────────────

/// Owns the `mmap`-backed host memory region that backs the KVM guest physical
/// address space.
///
/// Every read and write into guest memory **must** go through the methods on
/// this type; direct pointer arithmetic outside this file is not permitted.
/// This is the primary enforcement point for the hypervisor-escape prevention
/// rule: the guest can never cause the host to access memory outside this
/// allocation because every access is bounds-checked before dereferencing.
///
/// # Safety
///
/// `Send + Sync` is safe because:
/// - All public methods perform bounds checking before dereferencing.
/// - The `*mut u8` field is never exposed to callers; a pointer into it
///   only for a range checked first (`GuestSlice::as_mut_ptr`), and no
///   `&mut [u8]` into it at all.
/// - The allocation is exclusively owned by this type; no other object holds a
///   live pointer to the same region (the KVM kernel side accesses it via the
///   mapped physical region, which is controlled by the hypervisor, not a raw
///   pointer visible to safe Rust code).
pub struct GuestMemory {
    ptr:  *mut u8,
    size: usize,
    /// The regions past the low memory (ADR-0203 stage 2), each KVM's
    /// slot of its index + 1, set once and in order ([`Self::add_region`]):
    /// a WE process's high-memory pool (ADR-0187), mapped when the process
    /// turns out to run a WE program (`enable_pool`).
    extra: [std::sync::OnceLock<Region>; MAX_EXTRA_REGIONS],
    /// Held while a region is added, so two adds take two slots.
    adding: std::sync::Mutex<()>,
    /// The shared-arena blocks this process may reach through a guest
    /// address (ADR-0049 addendum); `None`: no session arena, nothing to
    /// check.
    arena: std::sync::RwLock<Option<ArenaGuard>>,
}

/// A range of guest-physical memory and the host mapping behind it
/// (ADR-0203 stage 2): the low memory is the first, KVM's slot 0; a WE
/// process's pool another. A region past 4 GB is one more of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    /// Its first guest-physical address.
    pub base: GuestPhys,
    /// Its size in bytes.
    pub size: GuestPhys,
    /// KVM's memory slot for it.
    pub slot: u32,
    ptr: *mut u8,
}

impl Region {
    /// Its end (one past its last byte).
    pub fn end(&self) -> GuestPhys { self.base + self.size }
    /// The host address of its mapping, which KVM's slot is given.
    pub fn host_addr(&self) -> u64 { self.ptr as u64 }
}

/// Most regions past the low memory (Warpine's bound): a WE process's
/// pool, its first frames with their tables, its shared graphics memory,
/// and the regions of more frames.
pub const MAX_EXTRA_REGIONS: usize = 3 + super::constants::WE_EXT_MORE_REGIONS as usize;
/// A region's base and size are multiples of this, so the host can back
/// the guest's 2 MB pages with large pages of its own.
const REGION_ALIGN: GuestPhys = 2 << 20;

/// An anonymous mapping of `size` bytes starting on a 2 MB boundary, not
/// reserved (`MAP_NORESERVE`: pages cost memory only once touched), zero.
/// None when the host refuses it.
fn map_aligned(size: usize) -> Option<*mut u8> {
    const ALIGN: usize = 2 << 20;
    let span = size.checked_add(ALIGN)?;
    // SAFETY: a new anonymous mapping; the result is checked.
    let raw = unsafe {
        libc::mmap(ptr::null_mut(), span, libc::PROT_READ | libc::PROT_WRITE,
                   libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE, -1, 0)
    };
    if raw == libc::MAP_FAILED { return None; }
    let start = raw as usize;
    let head = start.next_multiple_of(ALIGN) - start;
    let tail = span - head - size;
    // SAFETY: both ranges lie inside the mapping just made, outside the
    // `size` bytes kept from `start + head`; nothing refers to them.
    unsafe {
        if head > 0 { libc::munmap(raw, head); }
        if tail > 0 { libc::munmap((start + head + size) as *mut libc::c_void, tail); }
    }
    Some((start + head) as *mut u8)
}

/// A guest-physical address in the host (ADR-0203): 64 bits, so that a
/// region past 4 GB (a pool larger than 2 GB, memory past the window) can
/// be added at the core without changing it. The accessors above it still
/// take `u32` addresses, which widen into it.
pub type GuestPhys = u64;

/// `gpa..gpa + len` as a 32-bit address when it lies wholly below 4 GB,
/// where the `u32` accessors and their checks (Warpine's protected memory,
/// the shared arena, the thread-local page) apply (ADR-0203 stage 3).
pub(crate) fn low_address(gpa: GuestPhys, len: usize) -> Option<u32> {
    let end = gpa.checked_add(len.max(1) as GuestPhys)?;
    if end <= 1 << 32 { u32::try_from(gpa).ok() } else { None }
}

/// A held block of the shared arena: guest addresses `start..end`, and
/// whether this process may write it.
pub type HeldBlock = (u32, u32, bool);

/// A host access to guest memory in progress: inside the shared arena it
/// holds the holds' read lock, so no block it reaches is let go until it
/// ends ([`GuestMemory::arena_access`]).
pub struct ArenaPin<'a>(#[allow(dead_code)] Option<std::sync::RwLockReadGuard<'a, Option<ArenaGuard>>>);

/// A writable range of guest memory ([`GuestMemory::slice_mut`]), pinned
/// as [`ArenaPin`] says for as long as it lives.
///
/// It hands out no Rust reference to the bytes (code review 2026-12-08):
/// guest memory is shared with the guest's vCPUs and with every other
/// host thread, and two views of one range may exist at once, so a
/// `&mut [u8]` from safe code would alias. Its methods copy in and out
/// through the raw pointer instead, and the range was checked once, when
/// it was made.
pub struct GuestSlice<'a> {
    ptr: *mut u8,
    len: usize,
    _pin: ArenaPin<'a>,
    _mem: std::marker::PhantomData<&'a GuestMemory>,
}

impl GuestSlice<'_> {
    /// Its length in bytes.
    pub fn len(&self) -> usize { self.len }

    /// Whether it is empty.
    pub fn is_empty(&self) -> bool { self.len == 0 }

    /// Set every byte to `byte`.
    pub fn fill(&mut self, byte: u8) {
        // SAFETY: `slice_mut` checked that `len` bytes from `ptr` lie in
        // the mapping, which outlives `'a`; a raw write makes no reference
        // that another view of the bytes could alias.
        unsafe { std::ptr::write_bytes(self.ptr, byte, self.len) }
    }

    /// Copy `src` to its start: as many bytes as both have.
    pub fn copy_from_slice(&mut self, src: &[u8]) {
        let n = src.len().min(self.len);
        // SAFETY: `n` bytes from `ptr` lie in the mapping (see `fill`);
        // `src` is a host buffer of at least `n` bytes; `copy` allows an
        // overlap.
        unsafe { std::ptr::copy(src.as_ptr(), self.ptr, n) }
    }

    /// Its bytes, copied out.
    pub fn to_vec(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.len];
        // SAFETY: `len` bytes from `ptr` lie in the mapping (see `fill`);
        // `out` is a new buffer of `len` bytes.
        unsafe { std::ptr::copy(self.ptr, out.as_mut_ptr(), self.len) }
        out
    }

    /// Fill it with exactly its length from `reader`, through a host
    /// buffer (`Read::read_exact`); on an error some bytes may be written.
    pub fn read_exact_from(&mut self, reader: &mut (impl std::io::Read + ?Sized)) -> std::io::Result<()> {
        let mut buf = vec![0u8; self.len];
        reader.read_exact(&mut buf)?;
        self.copy_from_slice(&buf);
        Ok(())
    }

    /// The address of its first byte, for a system call that writes into
    /// it (at most [`Self::len`] bytes).
    pub fn as_mut_ptr(&mut self) -> *mut u8 { self.ptr }
}

/// What [`GuestMemory`] knows of this process's holds in the shared arena.
pub struct ArenaGuard {
    /// The blocks held, as of the last look at the session's table.
    pub holds: Vec<HeldBlock>,
    /// Look again (the session's table, read without its lock: it is
    /// replaced by rename, so a read sees one whole version); `None` when
    /// it cannot be read, which keeps the holds known.
    pub refresh: std::sync::Arc<dyn Fn() -> Option<Vec<HeldBlock>> + Send + Sync>,
    /// Bumped by each [`GuestMemory::set_arena_holds`] (a change made
    /// under the table's lock): a refresh read before it is stale and is
    /// not kept (it could list a block just let go).
    generation: u64,
}

impl ArenaGuard {
    /// A guard knowing `holds`, looking again with `refresh`.
    pub fn new(holds: Vec<HeldBlock>, refresh: Box<dyn Fn() -> Option<Vec<HeldBlock>> + Send + Sync>) -> Self {
        ArenaGuard { holds, refresh: refresh.into(), generation: 0 }
    }
}

/// Whether `start..end` lies inside held blocks (writable ones for a
/// write); blocks may follow each other.
fn covered(holds: &[HeldBlock], start: u64, end: u64, write: bool) -> bool {
    let mut at = start;
    while at < end {
        match holds.iter().find(|&&(s, e, w)| u64::from(s) <= at && at < u64::from(e) && (w || !write)) {
            Some(&(_, e, _)) => at = u64::from(e),
            None => return false,
        }
    }
    true
}

// SAFETY: `GuestMemory` owns its mapping for its whole life; the raw
// pointer is only a base address. Every access copies through `ptr_at`'s
// bounds check (or a `GuestSlice` pinned against unmapping), so sharing it
// between the vCPU threads is no more than sharing the guest's RAM, which
// the guest itself already does; the arena guard is behind an RwLock.
unsafe impl Send for GuestMemory {}
// SAFETY: as for `Send`.
unsafe impl Sync for GuestMemory {}

impl GuestMemory {
    /// Allocate `size` bytes of anonymous, zero-initialised memory for use as
    /// the KVM guest physical address space.
    ///
    /// Panics if `mmap` fails (unrecoverable — no guest memory → no execution).
    ///
    /// The mapping starts on a 2 MB boundary, so the host can back the
    /// guest's 2 MB pages (PAE, ADR-0131) with large pages of its own; an
    /// unaligned mapping is suspected in the random triple faults of PAE
    /// guests on some nested hosts (ADR-0131 addendum).
    pub fn alloc(size: usize) -> Self {
        let p = map_aligned(size).unwrap_or_else(|| panic!(
            "Failed to mmap {} bytes for guest memory: {}", size, std::io::Error::last_os_error()));
        // A new anonymous mapping is zero already: no memset, which would
        // make all of guest memory resident in every process (code review
        // 2026-12-03).
        GuestMemory { ptr: p, size, extra: std::array::from_fn(|_| std::sync::OnceLock::new()),
                      adding: std::sync::Mutex::new(()), arena: std::sync::RwLock::new(None) }
    }

    /// The low memory, the first region.
    fn low(&self) -> Region {
        Region { base: 0, size: self.size as GuestPhys, slot: 0, ptr: self.ptr }
    }

    /// Every region, the low memory first, the others in the order they
    /// were added.
    pub fn regions(&self) -> impl Iterator<Item = Region> + '_ {
        // Set in order: the first unset one ends them (a look-up need not
        // go through the places of a hundred regions never added).
        std::iter::once(self.low()).chain(self.extra.iter().map_while(|r| r.get().copied()))
    }

    /// Map a region of `size` bytes at guest-physical `base` (ADR-0203
    /// stage 2), zero and not reserved (pages cost memory once touched),
    /// and give it with its KVM slot, which the caller registers; the same
    /// region again when it is mapped already. None when the range is not
    /// 2 MB aligned, overlaps another region, there is no slot left or the
    /// host refuses the memory.
    pub fn add_region(&self, base: GuestPhys, size: GuestPhys) -> Option<Region> {
        if size == 0 || !base.is_multiple_of(REGION_ALIGN) || !size.is_multiple_of(REGION_ALIGN) { return None; }
        let end = base.checked_add(size)?;
        let _adding = self.adding.lock_or_recover();
        if let Some(r) = self.regions().find(|r| r.slot != 0 && r.base == base && r.size == size) { return Some(r); }
        if self.regions().any(|r| base < r.end() && r.base < end) { return None; }
        let free = self.extra.iter().position(|r| r.get().is_none())?;
        let ptr = map_aligned(usize::try_from(size).ok()?)?;
        let region = Region { base, size, slot: free as u32 + 1, ptr };
        // Only adds set a slot, and they hold `adding`: this one is free.
        let _ = self.extra[free].set(region);
        Some(region)
    }

    /// Map the high-memory pool of a WE process (ADR-0187), a region at
    /// `WE_POOL_BASE`; the same region again when it is mapped already.
    /// None when the host refuses the memory.
    pub fn enable_pool(&self) -> Option<Region> {
        self.add_region(GuestPhys::from(WE_POOL_BASE), GuestPhys::from(WE_POOL_SIZE))
    }

    /// Whether the process has a high-memory pool (a WE program's).
    pub fn has_pool(&self) -> bool { self.region_of(GuestPhys::from(WE_POOL_BASE)).is_some() }

    /// The region guest-physical `gpa` lies in.
    pub fn region_of(&self, gpa: GuestPhys) -> Option<Region> {
        self.regions().find(|r| (r.base..r.end()).contains(&gpa))
    }

    /// The end of the guest memory `offset` lies in: the low memory's size,
    /// or a WE process's pool's end (ADR-0187); None outside both.
    pub fn region_end(&self, offset: u32) -> Option<u32> {
        self.region_end_phys(GuestPhys::from(offset)).and_then(|e| u32::try_from(e).ok())
    }

    /// [`Self::region_end`] for any guest-physical address (ADR-0203).
    pub fn region_end_phys(&self, gpa: GuestPhys) -> Option<GuestPhys> {
        self.region_of(gpa).map(|r| r.end())
    }

    /// Check guest addresses in the shared arena from now on (`guard`):
    /// an access through a guest address that touches the arena must lie
    /// in blocks the process holds (ADR-0049 addendum).
    pub fn guard_arena(&self, guard: ArenaGuard) {
        *self.arena.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(guard);
    }

    /// The blocks the process holds now: called under the session table's
    /// lock after a change of it, so it overrules any refresh read before.
    pub fn set_arena_holds(&self, holds: Vec<HeldBlock>) {
        if let Some(g) = self.arena.write().unwrap_or_else(std::sync::PoisonError::into_inner).as_mut() {
            g.holds = holds;
            g.generation += 1;
        }
    }

    /// Whether a guest-address access of `len` bytes at `offset` may touch
    /// the shared arena (see [`Self::arena_access`]).
    pub fn arena_allows(&self, offset: u32, len: usize, write: bool) -> bool {
        self.arena_access(offset, len, write).is_some()
    }

    /// May a guest-address access of `len` bytes at `offset` touch the
    /// shared arena: outside it, or inside blocks the process holds
    /// (writable ones for a write)? A miss looks at the session's table
    /// again first: another process may have just given a block. The pin
    /// returned holds the holds' lock for an access inside the arena, so
    /// that letting a block go (`set_arena_holds`, before the session's
    /// table is unlocked) waits until the access is done (ADR-0049
    /// addendum): keep it until the copy ends.
    pub fn arena_access(&self, offset: u32, len: usize, write: bool) -> Option<ArenaPin<'_>> {
        use super::constants::{SHARED_ARENA_BASE, SHARED_ARENA_SIZE};
        let (lo, hi) = (u64::from(SHARED_ARENA_BASE), u64::from(SHARED_ARENA_BASE) + u64::from(SHARED_ARENA_SIZE));
        let (start, end) = (u64::from(offset), u64::from(offset).saturating_add(len.max(1) as u64));
        if end <= lo || start >= hi {
            return Some(ArenaPin(None));
        }
        let (start, end) = (start.max(lo), end.min(hi));
        let read = || self.arena.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (refresh, seen) = {
            let g = read();
            let Some(guard) = g.as_ref() else { return Some(ArenaPin(None)) };
            if covered(&guard.holds, start, end, write) { return Some(ArenaPin(Some(g))); }
            (guard.refresh.clone(), guard.generation)
        };
        // Read without the guard's lock, so a change of the holds need not
        // wait for a file read.
        let holds = refresh()?;
        {
            let mut g = self.arena.write().unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(guard) = g.as_mut() else { return Some(ArenaPin(None)) };
            // When the table changed under its lock meanwhile, what was read
            // may be older than that change (security audit 2026-11-25, H3).
            if guard.generation == seen {
                guard.holds = holds;
            }
        }
        // Pinned again under the read lock, the holds as they are now.
        let g = read();
        let covers = g.as_ref().is_none_or(|guard| covered(&guard.holds, start, end, write));
        covers.then_some(ArenaPin(Some(g)))
    }

    /// Total size of the guest memory region in bytes.
    pub fn size(&self) -> usize { self.size }

    /// Host virtual address of the base of the region.
    ///
    /// This value is passed to KVM (`KVM_SET_USER_MEMORY_REGION`) so the
    /// hypervisor knows where the guest physical pages live in host VA space.
    /// It must not be used to derive pointers for direct access — use
    /// [`ptr_at`] instead.
    pub fn host_base_addr(&self) -> u64 { self.ptr as u64 }

    /// Returns a checked raw pointer at `offset` for an access of `len` bytes,
    /// or `None` if `offset..offset+len` would exceed the allocation bounds.
    pub fn ptr_at(&self, offset: u32, len: usize) -> Option<*mut u8> {
        self.ptr_at_phys(GuestPhys::from(tlm_translate(offset, len)), len)
    }

    /// The host pointer to guest-physical `gpa..gpa + len`, wholly inside
    /// one region (the low memory, a WE process's pool, any other the table
    /// holds); None otherwise. The core every access goes through, at 64
    /// bits (ADR-0203); the thread-local page is translated by the caller
    /// (`ptr_at`).
    pub(crate) fn ptr_at_phys(&self, gpa: GuestPhys, len: usize) -> Option<*mut u8> {
        let end = gpa.checked_add(len as GuestPhys)?;
        let r = self.regions().find(|r| gpa >= r.base && end <= r.end())?;
        // SAFETY: `r.base <= gpa` and `gpa + len <= r.base + r.size` were
        // checked just above, so `gpa - r.base + len <= r.size`, which fits
        // a usize (the region's mapping is that many bytes), and the pointer
        // stays inside the mapping of `r.size` bytes that `r.ptr` heads.
        Some(unsafe { r.ptr.add((gpa - r.base) as usize) })
    }

    /// Give the host pages of `len` bytes at guest-physical `gpa` back
    /// (`MADV_DONTNEED`): they cost no memory until touched again, and read
    /// as zero then (WE's memory past 4 GB, freed: ADR-0203 addendum,
    /// hardening). Only in a region added to the table (slot 1 and up,
    /// private anonymous mappings), page aligned; never the low memory,
    /// whose shared arena is a shared mapping. False when it was not done.
    pub fn discard_phys(&self, gpa: GuestPhys, len: usize) -> bool {
        const PAGE: GuestPhys = 4096;
        if len == 0 || !gpa.is_multiple_of(PAGE) || !(len as GuestPhys).is_multiple_of(PAGE) { return false; }
        if !self.region_of(gpa).is_some_and(|r| r.slot != 0) { return false; }
        let Some(ptr) = self.ptr_at_phys(gpa, len) else { return false };
        // SAFETY: `ptr..ptr + len` lies wholly inside one region's private
        // anonymous mapping (checked by `ptr_at_phys`), page aligned; no
        // reference into it is held across this call (all accesses copy
        // through the pointer helpers). MADV_DONTNEED drops the pages, which
        // read as zero when next touched; KVM's mappings of them follow.
        unsafe { libc::madvise(ptr.cast::<libc::c_void>(), len, libc::MADV_DONTNEED) == 0 }
    }

    /// Put `len` bytes of the file `fd` from `from` on in place of the pages
    /// at `gpa`, shared: only in the region for that (`WE_SHARED_BASE`), whole
    /// pages. The caller passes a file that cannot shrink and is so long,
    /// so that no access can fault. What KVM had mapped there goes with the
    /// pages; the guest's own translations are the caller's to flush.
    pub fn share_phys(&self, gpa: GuestPhys, len: usize, fd: std::os::fd::BorrowedFd<'_>, from: u64) -> bool {
        use std::os::fd::AsRawFd;
        let Ok(from) = libc::off_t::try_from(from) else { return false };
        from % 4096 == 0 && self.replace_shared(gpa, len, libc::MAP_SHARED, fd.as_raw_fd(), from)
    }

    /// Put fresh pages, zero and not reserved, in place of a file's at `gpa`
    /// ([`Self::share_phys`]).
    pub fn unshare_phys(&self, gpa: GuestPhys, len: usize) -> bool {
        self.replace_shared(gpa, len, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE, -1, 0)
    }

    fn replace_shared(&self, gpa: GuestPhys, len: usize, flags: libc::c_int, fd: libc::c_int, from: libc::off_t) -> bool {
        const PAGE: GuestPhys = 4096;
        if len == 0 || !gpa.is_multiple_of(PAGE) || !(len as GuestPhys).is_multiple_of(PAGE) { return false; }
        if !self.region_of(gpa).is_some_and(|r| r.base == super::constants::WE_SHARED_BASE) { return false; }
        let Some(at) = self.ptr_at_phys(gpa, len) else { return false };
        // SAFETY: `at..at + len` lies wholly inside the region's mapping
        // (`ptr_at_phys`), which this type owns; MAP_FIXED replaces exactly
        // those pages. No reference into them is held (all accesses copy
        // through the pointer helpers).
        let raw = unsafe { libc::mmap(at.cast(), len, libc::PROT_READ | libc::PROT_WRITE, flags | libc::MAP_FIXED, fd, from) };
        raw != libc::MAP_FAILED
    }

    /// Ask the host to back `len` bytes at guest-physical `gpa` with
    /// transparent huge pages (`MADV_HUGEPAGE`), in a region added to the
    /// table; false when it was not done (a host without them).
    pub fn advise_huge_phys(&self, gpa: GuestPhys, len: usize) -> bool {
        if !self.region_of(gpa).is_some_and(|r| r.slot != 0) { return false; }
        let Some(ptr) = self.ptr_at_phys(gpa, len) else { return false };
        // SAFETY: `ptr..ptr + len` lies wholly inside one region's private
        // anonymous mapping (checked by `ptr_at_phys`); MADV_HUGEPAGE only
        // advises how the host backs it, changing no content.
        unsafe { libc::madvise(ptr.cast::<libc::c_void>(), len, libc::MADV_HUGEPAGE) == 0 }
    }

    /// Ask the host to back `len` bytes at guest-physical `gpa` with small
    /// pages only (`MADV_NOHUGEPAGE`): memory used sparsely, a page here
    /// and there, where a host giving huge pages always would spend 2 MB on
    /// each (WE's page tables past 4 GB, ADR-0210 stage 5). Only past the
    /// first slot; false when the host refuses.
    pub fn advise_small_phys(&self, gpa: GuestPhys, len: usize) -> bool {
        if !self.region_of(gpa).is_some_and(|r| r.slot != 0) { return false; }
        let Some(ptr) = self.ptr_at_phys(gpa, len) else { return false };
        // SAFETY: as in `advise_huge_phys`: inside one region's private
        // anonymous mapping; MADV_NOHUGEPAGE changes no content.
        unsafe { libc::madvise(ptr.cast::<libc::c_void>(), len, libc::MADV_NOHUGEPAGE) == 0 }
    }

    /// Put the first `len` bytes of the file `fd` in place of the guest
    /// pages at `offset..offset + len`, shared (`MAP_SHARED | MAP_FIXED`):
    /// the shared arena (`shared_arena.rs`). The range must be page aligned
    /// and inside the allocation; the bounds every access checks stay the
    /// same, since the mapping replaces pages within them. The caller must
    /// pass a file that cannot shrink (a sealed memfd), so no access through
    /// this region can fault on a page past the file's end.
    pub fn map_shared(&self, offset: u32, len: usize, fd: std::os::fd::BorrowedFd<'_>) -> std::io::Result<()> {
        use std::os::fd::AsRawFd;
        const PAGE: usize = 4096;
        let off = offset as usize;
        if !off.is_multiple_of(PAGE) || !len.is_multiple_of(PAGE) || len == 0
            || off.checked_add(len).is_none_or(|end| end > self.size) {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
        }
        // SAFETY: the target range lies inside this allocation (checked
        // above), which this type owns; MAP_FIXED replaces exactly those
        // pages and nothing else of the process. No reference into the range
        // is held across this call (all accesses copy through `ptr_at`).
        let raw = unsafe {
            libc::mmap(
                self.ptr.add(off) as *mut libc::c_void, len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_FIXED,
                fd.as_raw_fd(), 0,
            )
        };
        if raw == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    /// Read a `Copy` value from guest memory at `offset`.
    /// Returns `None` if the access would be out of bounds.
    pub fn read<T: Copy>(&self, offset: u32) -> Option<T> {
        let _pin = self.arena_access(offset, std::mem::size_of::<T>(), false)?;
        let p = self.ptr_at(offset, std::mem::size_of::<T>())?;
        // SAFETY: `ptr_at` checked that the whole value lies inside the
        // mapping; the read is unaligned-safe and `T` is plain data.
        Some(unsafe { ptr::read_unaligned(p as *const T) })
    }

    /// Write a `Copy` value to guest memory at `offset`.
    /// Returns `None` if the access would be out of bounds, or would touch
    /// Warpine's protected memory ([`protected`]).
    pub fn write<T: Copy>(&self, offset: u32, val: T) -> Option<()> {
        if protected(offset, std::mem::size_of::<T>()) {
            return None;
        }
        let _pin = self.arena_access(offset, std::mem::size_of::<T>(), true)?;
        self.write_system(offset, val)
    }

    /// Copy `data` into guest memory starting at `offset`.
    /// Returns `None` if the write would be out of bounds, or would touch
    /// Warpine's protected memory ([`protected`]).
    pub fn write_bytes(&self, offset: u32, data: &[u8]) -> Option<()> {
        if protected(offset, data.len()) {
            return None;
        }
        let _pin = self.arena_access(offset, data.len(), true)?;
        self.write_bytes_system(offset, data)
    }

    /// [`Self::write`] into Warpine's protected memory too: only for its
    /// own structures (descriptor tables, page tables), never at an
    /// address a guest gave.
    pub fn write_system<T: Copy>(&self, offset: u32, val: T) -> Option<()> {
        let p = self.ptr_at(offset, std::mem::size_of::<T>())?;
        // SAFETY: `ptr_at` checked that the whole value lies inside the
        // mapping; the write is unaligned-safe.
        unsafe { ptr::write_unaligned(p as *mut T, val); }
        Some(())
    }

    /// [`Self::write_bytes`] into Warpine's protected memory too (see
    /// [`Self::write_system`]).
    pub fn write_bytes_system(&self, offset: u32, data: &[u8]) -> Option<()> {
        let p = self.ptr_at(offset, data.len())?;
        // SAFETY: `ptr_at` checked that `data.len()` bytes from `p` lie
        // inside the mapping; `data` is host memory, so they do not overlap.
        unsafe { ptr::copy_nonoverlapping(data.as_ptr(), p, data.len()); }
        Some(())
    }

    /// Copy `len` bytes out of guest memory; `None` if out of bounds.
    pub fn read_bytes(&self, offset: u32, len: usize) -> Option<Vec<u8>> {
        let _pin = self.arena_access(offset, len, false)?;
        let p = self.ptr_at(offset, len)?;
        // SAFETY: `ptr_at` checked that `len` bytes from `p` lie inside
        // the mapping; they are copied out at once.
        Some(unsafe { std::slice::from_raw_parts(p, len) }.to_vec())
    }

    /// [`Self::read`] at a 64-bit guest-physical address (ADR-0203 stage 3):
    /// below 4 GB the `u32` form; past it the region holding the whole
    /// value. No region past 4 GB holds Warpine's structures, the shared
    /// arena or the thread-local page, which all lie in the low memory.
    pub fn read_phys<T: Copy>(&self, gpa: GuestPhys) -> Option<T> {
        if let Some(a) = low_address(gpa, std::mem::size_of::<T>()) { return self.read(a); }
        let p = self.ptr_at_phys(gpa, std::mem::size_of::<T>())?;
        // SAFETY: `ptr_at_phys` checked that the whole value lies inside
        // one region's mapping; the read is unaligned-safe, `T` plain data.
        Some(unsafe { ptr::read_unaligned(p as *const T) })
    }

    /// [`Self::write`] at a 64-bit guest-physical address (see
    /// [`Self::read_phys`]).
    pub fn write_phys<T: Copy>(&self, gpa: GuestPhys, val: T) -> Option<()> {
        if let Some(a) = low_address(gpa, std::mem::size_of::<T>()) { return self.write(a, val); }
        let p = self.ptr_at_phys(gpa, std::mem::size_of::<T>())?;
        // SAFETY: as in `read_phys`; the write is unaligned-safe.
        unsafe { ptr::write_unaligned(p as *mut T, val); }
        Some(())
    }

    /// [`Self::read_bytes`] at a 64-bit guest-physical address.
    pub fn read_bytes_phys(&self, gpa: GuestPhys, len: usize) -> Option<Vec<u8>> {
        if let Some(a) = low_address(gpa, len) { return self.read_bytes(a, len); }
        let p = self.ptr_at_phys(gpa, len)?;
        // SAFETY: `ptr_at_phys` checked that `len` bytes from `p` lie in
        // one region's mapping; they are copied out at once.
        Some(unsafe { std::slice::from_raw_parts(p, len) }.to_vec())
    }

    /// [`Self::write_bytes`] at a 64-bit guest-physical address.
    pub fn write_bytes_phys(&self, gpa: GuestPhys, data: &[u8]) -> Option<()> {
        if let Some(a) = low_address(gpa, data.len()) { return self.write_bytes(a, data); }
        let p = self.ptr_at_phys(gpa, data.len())?;
        // SAFETY: `ptr_at_phys` checked that `data.len()` bytes from `p`
        // lie in one region's mapping; `data` is host memory.
        unsafe { ptr::copy_nonoverlapping(data.as_ptr(), p, data.len()); }
        Some(())
    }

    /// A writable range of guest memory at `offset..offset+len`, pinned
    /// while it lives ([`ArenaPin`]); `None` if the range would be out of
    /// bounds, in Warpine's protected memory or in a shared block not held
    /// writable. Keep it no longer than the access: letting a shared block
    /// go waits for it. It gives no `&mut [u8]` ([`GuestSlice`]), so views
    /// of the same bytes never alias.
    pub fn slice_mut(&self, offset: u32, len: usize) -> Option<GuestSlice<'_>> {
        if protected(offset, len) {
            return None;
        }
        let pin = self.arena_access(offset, len, true)?;
        let ptr = self.ptr_at(offset, len)?;
        Some(GuestSlice { ptr, len, _pin: pin, _mem: std::marker::PhantomData })
    }
}

impl Drop for GuestMemory {
    fn drop(&mut self) {
        // SAFETY: `ptr` / `size` are the mapping `new` kept; it is unmapped
        // once, here, when nothing borrows guest memory any more.
        unsafe { libc::munmap(self.ptr as *mut libc::c_void, self.size); }
        for r in self.extra.iter().filter_map(|r| r.get()) {
            // SAFETY: the region's mapping, `size` bytes (a usize, as
            // `add_region` mapped it), unmapped once, here, as the main
            // mapping is.
            unsafe { libc::munmap(r.ptr as *mut libc::c_void, r.size as usize); }
        }
    }
}

// ── Loader helper methods (thin wrappers over GuestMemory) ───────────────────

/// The longest window text read from a guest (an MLE's whole text; 1 MB).
pub const MAX_WINDOW_TEXT_LEN: usize = 1 << 20;

/// The longest string read from the guest, but a window's text.
const MAX_GUEST_STRING_LEN: usize = 4096;

impl super::Loader {
    /// Whether an API call may write its output (`len` bytes) at `offset`:
    /// inside guest memory, not Warpine's protected memory, in a shared
    /// block the process holds writable, and not on a page the guest sees
    /// read-only. Checked before a call makes something (a shared block, a
    /// semaphore) whose handle it then writes there, so that nothing is
    /// made and lost (code review 2026-12-03: `guest_ptr` checked neither
    /// protection nor write access). NULL is no place for an output: the
    /// one check of ADR-0193 rule 6 (the former `guest_output_ok` folded in).
    pub fn guest_output_ok(&self, offset: u32, len: usize) -> bool {
        offset != 0 && !protected(offset, len) && self.shared.guest_mem.ptr_at(offset, len).is_some()
            && self.shared.guest_mem.arena_allows(offset, len, true) && self.guest_pages_writable(offset, len)
    }

    /// Returns a checked raw pointer into guest memory, or `None` if OOB.
    /// Tests only: it skips the protected-memory and page checks every
    /// other accessor makes (code review 2026-12-04).
    #[cfg(test)]
    pub fn guest_ptr(&self, offset: u32, len: usize) -> Option<*mut u8> {
        if !self.shared.guest_mem.arena_allows(offset, len, false) {
            return None;
        }
        self.shared.guest_mem.ptr_at(offset, len)
    }

    /// Read a value from guest memory with bounds check; `None` where the
    /// program has no memory ([`Self::guest_pages_there`]), and in
    /// Warpine's protected memory ([`protected`]), which the guest cannot
    /// read either, so that no call echoes a word of it back (security
    /// audit 2026-11-25). Warpine's own reads there use [`Self::system_read`].
    pub fn guest_read<T: Copy>(&self, offset: u32) -> Option<T> {
        let len = std::mem::size_of::<T>();
        if protected(offset, len) || !self.guest_pages_there(offset, len) {
            return None;
        }
        self.shared.guest_mem.read::<T>(offset)
    }

    /// Read from Warpine's protected memory too: only for its own
    /// structures, never at an address a guest gave (the read side of
    /// [`Self::system_write`]).
    pub(crate) fn system_read<T: Copy>(&self, offset: u32) -> Option<T> {
        self.shared.guest_mem.read::<T>(offset)
    }

    /// Whether the program has memory at each page of the `len` bytes at
    /// `offset`, as [`Self::guest_pages_writable`] without the access: a
    /// call that reads where it has none fails, as the program itself would.
    /// An absent page is looked up in the memory managers, so no guest read
    /// is made under their locks.
    pub(crate) fn guest_pages_there(&self, offset: u32, len: usize) -> bool {
        use super::paging::{process_pte_at, pte_access, PageAccess};
        let page = super::constants::PAGE_SIZE as u64;
        let (first, end) = (u64::from(offset) & !(page - 1), u64::from(offset) + len.max(1) as u64);
        (first..end).step_by(page as usize).all(|p| {
            let Ok(p) = u32::try_from(p) else { return true };
            let Some(entry) = process_pte_at(p).and_then(|at| self.system_read::<u64>(at)) else { return true };
            pte_access(entry) != PageAccess::None || self.absent_page_serves(p)
        })
    }

    /// Whether the guest's own pages let `len` bytes at `offset` be
    /// written: none of them is present read-only in the process's page
    /// tables (a read-only or code object of a module, memory `DosSetMem`
    /// took write access from), and none is absent where the program has no
    /// memory (`absent_page_serves`). Code
    /// review 2026-12-03: a host write for the guest (`DosRead` into its
    /// own code) bypassed the protection the guest itself has.
    fn guest_pages_writable(&self, offset: u32, len: usize) -> bool {
        use super::paging::{process_pte_at, pte_access};
        let page = super::constants::PAGE_SIZE as u64;
        let (first, end) = (u64::from(offset) & !(page - 1), u64::from(offset) + len.max(1) as u64);
        (first..end).step_by(page as usize).all(|p| {
            let Ok(p) = u32::try_from(p) else { return true };
            let Some(entry) = process_pte_at(p).and_then(|at| self.system_read::<u64>(at)) else { return true };
            let access = pte_access(entry);
            if access == super::paging::PageAccess::None { self.absent_page_serves(p) } else { access.writable() }
        })
    }

    /// Write a value to guest memory with bounds check; `None` on a page
    /// the guest may not write (see `guest_pages_writable`). Its result
    /// must be used (ADR-0193 rule 6, round four): a call fails on it, or
    /// writes through [`Self::write_out`] into an output it checked first.
    #[must_use = "a failed write must fail the call, or go through write_out after guest_output_ok"]
    pub fn guest_write<T: Copy>(&self, offset: u32, val: T) -> Option<()> {
        if !self.guest_pages_writable(offset, std::mem::size_of::<T>()) { return None; }
        self.shared.guest_mem.write::<T>(offset, val)
    }

    /// Copy bytes into guest memory with bounds check; `None` on a page
    /// the guest may not write.
    #[must_use = "a failed write must fail the call, or go through write_out_bytes after guest_output_ok"]
    pub fn guest_write_bytes(&self, offset: u32, data: &[u8]) -> Option<()> {
        if !self.guest_pages_writable(offset, data.len()) { return None; }
        self.shared.guest_mem.write_bytes(offset, data)
    }

    /// Write an output the call checked with [`Self::guest_output_ok`]
    /// before it changed anything (ADR-0193 rule 6). The write can fail
    /// only if another thread of the program took the page away in
    /// between; what the call did cannot be undone then, so the failure
    /// is logged, not reported (unverified: OS/2 leaves this undefined).
    pub fn write_out<T: Copy>(&self, offset: u32, val: T) {
        if self.guest_write(offset, val).is_none() {
            log::warn!("an output at {offset:#x} checked first was taken away before the call wrote it");
        }
    }

    /// [`Self::write_out`] for bytes.
    pub fn write_out_bytes(&self, offset: u32, data: &[u8]) {
        if self.guest_write_bytes(offset, data).is_none() {
            log::warn!("an output of {} bytes at {offset:#x} checked first was taken away before the call wrote it", data.len());
        }
    }

    /// A buffer the guest gives an API call to read from (`DosWrite`,
    /// `DosWriteQueue`, …): its bytes, `None` when out of bounds, in
    /// Warpine's protected memory ([`protected`]: the guest cannot read
    /// that either) or in a shared block the process does not hold. A
    /// block held read-only is readable. It must be the program's memory to
    /// its end: `DosWrite` with a wrong length copied gigabytes that nobody
    /// had, and other calls old bytes or zeros (api_abuse).
    pub fn guest_read_buffer(&self, offset: u32, len: usize) -> Option<Vec<u8>> {
        if protected(offset, len) || (len > 0 && !self.guest_pages_there(offset, len)) {
            return None;
        }
        self.shared.guest_mem.read_bytes(offset, len)
    }

    /// Copy `len` bytes out of guest memory; `None` if out of bounds, or in
    /// Warpine's protected memory: API calls copy what they read back where
    /// the guest can see it, and the guest cannot read that memory itself
    /// (security audit 2026-11-25; the same as [`Self::guest_read_buffer`]).
    pub fn guest_read_bytes(&self, offset: u32, len: usize) -> Option<Vec<u8>> {
        self.guest_read_buffer(offset, len)
    }

    /// [`Self::guest_read`] at a 64-bit guest-physical address (ADR-0203
    /// stage 3): below 4 GB with its checks, past it in the region holding
    /// it. For the WE call boundary's own reads (`we_lower_phys`).
    pub fn guest_read_phys<T: Copy>(&self, gpa: GuestPhys) -> Option<T> {
        match low_address(gpa, std::mem::size_of::<T>()) {
            Some(a) => self.guest_read(a),
            // Past 4 GB lies only the WE region, reached by its
            // program's own addresses (`we_read_bytes` …), page by page
            // through its entries, never by a guest-physical one (ADR-0210).
            None => None,
        }
    }

    /// [`Self::guest_write`] at a 64-bit guest-physical address.
    #[must_use = "a failed write must fail the call"]
    pub fn guest_write_phys<T: Copy>(&self, gpa: GuestPhys, val: T) -> Option<()> {
        match low_address(gpa, std::mem::size_of::<T>()) {
            Some(a) => self.guest_write(a, val),
            // Past 4 GB lies only the WE region, reached by its
            // program's own addresses (`we_read_bytes` …), page by page
            // through its entries, never by a guest-physical one (ADR-0210).
            None => None,
        }
    }

    /// [`Self::guest_read_bytes`] at a 64-bit guest-physical address.
    pub fn guest_read_bytes_phys(&self, gpa: GuestPhys, len: usize) -> Option<Vec<u8>> {
        match low_address(gpa, len) {
            Some(a) => self.guest_read_bytes(a, len),
            // Past 4 GB lies only the WE region, reached by its
            // program's own addresses (`we_read_bytes` …), page by page
            // through its entries, never by a guest-physical one (ADR-0210).
            None => None,
        }
    }

    /// [`Self::guest_write_bytes`] at a 64-bit guest-physical address.
    #[must_use = "a failed write must fail the call"]
    pub fn guest_write_bytes_phys(&self, gpa: GuestPhys, data: &[u8]) -> Option<()> {
        match low_address(gpa, data.len()) {
            Some(a) => self.guest_write_bytes(a, data),
            // Past 4 GB lies only the WE region, reached by its
            // program's own addresses (`we_read_bytes` …), page by page
            // through its entries, never by a guest-physical one (ADR-0210).
            None => None,
        }
    }

    /// Write into Warpine's protected memory (descriptor tables, page
    /// tables): only for Warpine's own structures, never at an address a
    /// guest gave (`GuestMemory::write_system`).
    pub(crate) fn system_write<T: Copy>(&self, offset: u32, val: T) -> Option<()> {
        self.shared.guest_mem.write_system::<T>(offset, val)
    }

    /// Bytes into Warpine's protected memory (see [`Self::system_write`]).
    pub(crate) fn system_write_bytes(&self, offset: u32, data: &[u8]) -> Option<()> {
        self.shared.guest_mem.write_bytes_system(offset, data)
    }

    /// Get a mutable slice of guest memory with bounds check; `None` on a
    /// page the guest may not write.
    pub fn guest_slice_mut(&self, offset: u32, len: usize) -> Option<GuestSlice<'_>> {
        if !self.guest_pages_writable(offset, len) { return None; }
        self.shared.guest_mem.slice_mut(offset, len)
    }

    /// Allocate `size` bytes from the memory manager for Warpine's own use
    /// (an exception record, a container's arena): marked so the program's
    /// `DosFreeMem` refuses it (ADR-0193 rule 3), in one step.
    pub(crate) fn alloc_for_warpine(&self, size: u32) -> Option<u32> {
        self.shared.mem_mgr.lock_or_recover().alloc_kept(size)
    }

    /// Allocate `size` bytes (whole pages) from the memory manager, all
    /// zero, as OS/2 commits memory: a reused block is cleared, so nothing
    /// an earlier allocation or module left shows through.
    pub fn alloc_zeroed(&self, size: u32) -> Option<u32> {
        let (addr, stale) = self.shared.mem_mgr.lock_or_recover().alloc_reporting(size)?;
        if stale > 0 {
            self.guest_slice_mut(addr, stale as usize)?.fill(0);
        }
        Some(addr)
    }

    /// [`Self::alloc_zeroed`] for Warpine's own use (a module's objects),
    /// marked in the same hold as it is made (ADR-0193 rule 3).
    pub(crate) fn alloc_zeroed_kept(&self, size: u32) -> Option<u32> {
        let (addr, stale) = {
            let mut mm = self.shared.mem_mgr.lock_or_recover();
            let got = mm.alloc_reporting(size)?;
            mm.keep_from_program(got.0);
            got
        };
        if stale > 0 {
            self.guest_slice_mut(addr, stale as usize)?.fill(0);
        }
        Some(addr)
    }

    /// [`Self::alloc_zeroed`] in a WE process's high-memory pool (ADR-0187):
    /// its pages' states come from `DosAllocMem` alone, so the allocator's
    /// own record of them is dropped.
    pub fn pool_alloc_zeroed(&self, size: u32) -> Option<u32> {
        let (addr, stale) = {
            let mut pool = self.shared.pool_mgr.lock_or_recover();
            let got = pool.alloc_reporting(size);
            pool.take_pending();
            got?
        };
        if stale > 0 {
            self.guest_slice_mut(addr, stale as usize)?.fill(0);
        }
        Some(addr)
    }

    /// Read a null-terminated string from guest memory, decoding it with the
    /// process's active codepage (`SharedState::active_codepage`).
    ///
    /// Bytes 0x00–0x7F are always pure ASCII. Upper bytes (0x80–0xFF) are
    /// decoded via `codepage::cp_decode` using the current process codepage so
    /// that non-ASCII characters (accented letters, box-drawing, etc.) are
    /// rendered as the correct Unicode codepoints rather than raw Latin-1 values.
    pub fn read_guest_string(&self, ptr: u32) -> String {
        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        self.read_guest_string_cp(ptr, cp)
    }

    /// The path at `ptr`: `ERROR_INVALID_PARAMETER` where the program has no
    /// memory (an empty path is another thing: the current folder), and
    /// `ERROR_FILENAME_EXCED_RANGE` for one longer than strings are read.
    pub fn read_guest_path(&self, ptr: u32) -> Result<String, u32> {
        if ptr == 0 || self.guest_read::<u8>(ptr).is_none() { return Err(super::constants::ERROR_INVALID_PARAMETER); }
        let path = self.read_guest_string(ptr);
        let ends = |at: u32| self.guest_read::<u8>(at).is_none_or(|b| b == 0);
        // No codepage makes fewer characters of a string than a third of
        // its bytes.
        if path.len() >= MAX_GUEST_STRING_LEN / 3 && !(0..MAX_GUEST_STRING_LEN as u32).any(|i| ends(ptr.saturating_add(i))) {
            return Err(super::vfs::Os2Error::FILENAME_EXCED_RANGE.0);
        }
        Ok(path)
    }

    /// [`read_guest_string`](Self::read_guest_string) decoded with codepage
    /// `cp` (PM text uses the codepage of its message queue).
    pub fn read_guest_string_cp(&self, ptr: u32, cp: u32) -> String {
        self.read_guest_text(ptr, cp, MAX_GUEST_STRING_LEN)
    }

    /// A window's text (`WinSetWindowText`, `WinCreateWindow`'s
    /// `pszName`): as [`read_guest_string_cp`](Self::read_guest_string_cp)
    /// but up to [`MAX_WINDOW_TEXT_LEN`] bytes, the whole text of an MLE.
    pub fn read_window_text(&self, ptr: u32, cp: u32) -> String {
        self.read_guest_text(ptr, cp, MAX_WINDOW_TEXT_LEN)
    }

    /// The NUL-terminated string at `ptr`, at most `max` bytes, decoded
    /// with codepage `cp`.
    pub(crate) fn read_guest_text(&self, ptr: u32, cp: u32, max: usize) -> String {
        let base = ptr as usize;
        // The end of the memory it lies in (the pool's, ADR-0187).
        let Some(mem_end) = self.shared.guest_mem.region_end(ptr) else { return String::new() };
        let max_len = max.min(mem_end as usize - base);
        let mut bytes = Vec::with_capacity(64);
        for i in 0..max_len {
            // A string ends where Warpine's protected memory begins: the
            // guest cannot read past it itself (security audit 2026-11-25).
            let at = (base + i) as u32;
            if protected(at, 1) { break; }
            // And where the program's memory ends.
            if (i == 0 || at.is_multiple_of(super::constants::PAGE_SIZE)) && !self.guest_pages_there(at, 1) { break; }
            let byte = self.shared.guest_mem.read::<u8>(at).unwrap_or(0);
            if byte == 0 { break; }
            bytes.push(byte);
        }
        super::codepage::cp_decode(&bytes, cp)
    }
}

#[cfg(test)]
mod tests {
    use super::super::Loader;

    /// The arena guard: blocks that follow each other cover a range
    /// together, a gap or a read-only block refuses it, addresses outside
    /// the arena are not checked, and no guard checks nothing.
    #[test]
    fn the_arena_guard_allows_only_held_ranges() {
        use super::{covered, ArenaGuard, GuestMemory};
        use super::super::constants::{SHARED_ARENA_BASE as A, SHARED_ARENA_SIZE};
        let held = [(A, A + 0x1000, true), (A + 0x1000, A + 0x2000, true), (A + 0x3000, A + 0x4000, false)];
        assert!(covered(&held, u64::from(A) + 0xFF0, u64::from(A) + 0x1010, true), "across two blocks");
        assert!(!covered(&held, u64::from(A) + 0x1FF0, u64::from(A) + 0x3010, false), "a gap");
        assert!(covered(&held, u64::from(A) + 0x3000, u64::from(A) + 0x3004, false));
        assert!(!covered(&held, u64::from(A) + 0x3000, u64::from(A) + 0x3004, true), "read-only");
        let gm = GuestMemory::alloc(0x1000);
        assert!(gm.arena_allows(A, 4, true), "no guard: not checked");
        gm.guard_arena(ArenaGuard::new(held.to_vec(), Box::new(|| None)));
        assert!(gm.arena_allows(A + 4, 4, true));
        assert!(!gm.arena_allows(A + 0x2000, 4, false));
        assert!(gm.arena_allows(A - 8, 4, true) && gm.arena_allows(A + SHARED_ARENA_SIZE, 4, true), "outside");
        assert!(gm.arena_allows(A - 2, 4, false), "straddling its start into a held block");
        assert!(!gm.arena_allows(A + 0x1FFE, 4, false), "straddling into a gap");
        gm.set_arena_holds(Vec::new());
        assert!(!gm.arena_allows(A + 4, 4, false), "let go");
    }

    /// The 64-bit core (ADR-0203): the same pointers as the 32-bit
    /// accessors, regions looked up by any address, nothing past 4 GB yet,
    /// and no range wrapping or straddling two regions.
    #[test]
    fn guest_physical_addresses_are_looked_up_at_64_bits() {
        use super::{GuestMemory, GuestPhys};
        use super::super::constants::{WE_POOL_BASE, WE_POOL_END};
        let gm = GuestMemory::alloc(0x2000);
        assert_eq!(gm.ptr_at_phys(0x1000, 4), gm.ptr_at(0x1000, 4));
        assert_eq!(gm.ptr_at_phys(0x1FFC, 8), None, "past the low memory's end");
        assert_eq!(gm.ptr_at_phys(GuestPhys::MAX - 1, 4), None, "a range that wraps");
        assert_eq!(gm.region_end_phys(0x10), Some(0x2000));
        assert_eq!(gm.region_end_phys(GuestPhys::from(WE_POOL_BASE)), None, "no pool");
        assert!(gm.enable_pool().is_some());
        assert_eq!(gm.region_end_phys(GuestPhys::from(WE_POOL_BASE) + 8), Some(GuestPhys::from(WE_POOL_END)));
        assert_eq!(gm.region_end(WE_POOL_BASE + 8), Some(WE_POOL_END));
        assert_eq!(gm.ptr_at_phys(GuestPhys::from(WE_POOL_BASE) + 16, 4), gm.ptr_at(WE_POOL_BASE + 16, 4));
        assert!(gm.ptr_at_phys(GuestPhys::from(WE_POOL_END) - 4, 4).is_some());
        assert_eq!(gm.ptr_at_phys(GuestPhys::from(WE_POOL_END) - 2, 4), None, "straddling the pool's end");
        assert_eq!(gm.ptr_at_phys(1 << 32, 4), None, "nothing past 4 GB yet");
        assert_eq!(gm.region_end_phys(1 << 32), None);
    }

    /// ADR-0203 stage 2: the regions are a table, the low memory first
    /// (slot 0), the pool and any other added in order with their own KVM
    /// slots; a region past 4 GB is reached as any other, and the 32-bit
    /// accessors never reach it.
    #[test]
    fn guest_memory_is_a_table_of_regions() {
        use super::{GuestMemory, GuestPhys, MAX_EXTRA_REGIONS, REGION_ALIGN};
        use super::super::constants::WE_POOL_BASE;
        let gm = GuestMemory::alloc(0x2000);
        let low: Vec<(GuestPhys, GuestPhys, u32)> = gm.regions().map(|r| (r.base, r.size, r.slot)).collect();
        assert_eq!(low, vec![(0, 0x2000, 0)]);
        let pool = gm.enable_pool().expect("the pool");
        assert_eq!((pool.base, pool.slot), (GuestPhys::from(WE_POOL_BASE), 1));
        assert_eq!(gm.enable_pool(), Some(pool), "mapped once");
        // Past 4 GB.
        const HIGH: GuestPhys = 1 << 32;
        let high = gm.add_region(HIGH, REGION_ALIGN).expect("a region past 4 GB");
        assert_eq!((high.slot, high.end()), (2, HIGH + REGION_ALIGN));
        let p = gm.ptr_at_phys(HIGH + 8, 4).expect("reached");
        assert_eq!(p as u64, high.host_addr() + 8);
        assert_eq!(gm.region_end_phys(HIGH), Some(HIGH + REGION_ALIGN));
        assert_eq!(gm.ptr_at_phys(HIGH + REGION_ALIGN - 2, 4), None, "straddling its end");
        assert_eq!(gm.region_end(u32::MAX), None, "the 32-bit accessors stay below 4 GB");
        // Refused: overlapping, unaligned, empty.
        assert_eq!(gm.add_region(HIGH, REGION_ALIGN * 2), None, "overlapping");
        assert_eq!(gm.add_region(HIGH + 0x1000, REGION_ALIGN), None, "unaligned");
        assert_eq!(gm.add_region(2 * HIGH, 0), None, "empty");
        assert_eq!(gm.add_region(0, REGION_ALIGN), None, "over the low memory");
        // At most MAX_EXTRA_REGIONS besides the low memory.
        let added = (0..MAX_EXTRA_REGIONS as u64).filter(|i| gm.add_region(2 * HIGH + i * REGION_ALIGN, REGION_ALIGN).is_some()).count();
        assert_eq!(added, MAX_EXTRA_REGIONS - 2, "two slots were taken");
        assert_eq!(gm.regions().count(), MAX_EXTRA_REGIONS + 1);
    }

    /// ADR-0203 stage 3: the 64-bit accessors reach a region past 4 GB,
    /// and below 4 GB are the `u32` ones, their checks kept.
    #[test]
    fn the_64_bit_accessors_reach_past_4_gb() {
        use super::{low_address, protected, GuestMemory, GuestPhys, REGION_ALIGN};
        const HIGH: GuestPhys = 1 << 32;
        assert_eq!(low_address(0xFFFF_FFFC, 4), Some(0xFFFF_FFFC));
        assert_eq!(low_address(0xFFFF_FFFD, 4), None, "straddling 4 GB");
        assert_eq!(low_address(HIGH, 1), None);
        let gm = GuestMemory::alloc(0x2000);
        gm.add_region(HIGH, REGION_ALIGN).expect("a region past 4 GB");
        assert_eq!(gm.write_phys::<u64>(HIGH + 0x10, 0x1122_3344_5566_7788), Some(()));
        assert_eq!(gm.read_phys::<u64>(HIGH + 0x10), Some(0x1122_3344_5566_7788));
        assert_eq!(gm.write_bytes_phys(HIGH + REGION_ALIGN - 3, b"abc"), Some(()));
        assert_eq!(gm.read_bytes_phys(HIGH + REGION_ALIGN - 3, 3).as_deref(), Some(&b"abc"[..]));
        assert_eq!(gm.read_phys::<u32>(HIGH + REGION_ALIGN - 2), None, "past the region's end");
        assert_eq!(gm.read_phys::<u32>(2 * HIGH), None, "no region there");
        // Below 4 GB: the low memory through the u32 forms.
        assert_eq!(gm.write_phys::<u32>(0x1100, 7), Some(()));
        assert_eq!((gm.read::<u32>(0x1100), gm.read_phys::<u32>(0x1100)), (Some(7), Some(7)));
        let guarded = super::super::constants::SYSTEM_AREA_BASE;
        assert!(protected(guarded, 4));
        assert_eq!(gm.write_phys::<u32>(GuestPhys::from(guarded), 1), None, "protected memory stays refused");
    }

    /// Letting a shared block go waits for a host access to it in progress
    /// (ADR-0049 addendum): the session cannot hand the block to another
    /// process while a copy still reaches it; afterwards it is refused.
    #[test]
    fn letting_a_block_go_waits_for_an_access_in_progress() {
        use super::{ArenaGuard, GuestMemory};
        use super::super::constants::SHARED_ARENA_BASE as A;
        use std::sync::atomic::{AtomicBool, Ordering};
        let gm = GuestMemory::alloc(0x1000);
        gm.guard_arena(ArenaGuard::new(vec![(A, A + 0x1000, true)], Box::new(|| None)));
        let let_go = AtomicBool::new(false);
        std::thread::scope(|s| {
            let pin = gm.arena_access(A, 4, true).expect("held");
            let releaser = s.spawn(|| { gm.set_arena_holds(Vec::new()); let_go.store(true, Ordering::SeqCst); });
            std::thread::sleep(std::time::Duration::from_millis(50));
            assert!(!let_go.load(Ordering::SeqCst), "the block is not let go during the access");
            drop(pin);
            releaser.join().unwrap();
        });
        assert!(let_go.load(Ordering::SeqCst));
        assert!(gm.arena_access(A, 4, false).is_none(), "and refused afterwards");
        assert!(gm.arena_access(A - 4, 4, true).is_some(), "outside the arena: no pin needed");
    }

    /// Copies of guest-named memory do not reach Warpine's protected memory
    /// (security audit 2026-11-25): a byte buffer there is refused, and a
    /// string running into it ends there, while Warpine's own scalar reads
    /// of it still work.
    #[test]
    fn copies_of_guest_memory_stop_at_protected_memory() {
        use super::super::constants::SYSTEM_AREA_BASE;
        use super::super::paging::PROCESS_TABLES as P; // protected from here up
        let l = Loader::new_mock();
        assert_eq!(l.guest_read_bytes(SYSTEM_AREA_BASE, 8), None, "the GDT");
        assert_eq!(l.guest_read_bytes(P - 4, 8), None, "straddling into it");
        assert!(l.guest_read_bytes(P - 8, 8).is_some(), "just below");
        l.guest_write_bytes(P - 2, b"xy").unwrap();
        assert_eq!(l.read_guest_string(P - 2), "xy", "ends where protected memory begins");
        assert!(l.guest_read::<u64>(SYSTEM_AREA_BASE).is_none(), "nor a single value for a guest");
        assert!(l.system_read::<u64>(SYSTEM_AREA_BASE).is_some(), "Warpine's own reads");
    }

    /// A refresh that read the table before a change made under its lock
    /// is not kept (security audit 2026-11-25, H3): here the block is let
    /// go (`set_arena_holds`, from another thread) while the refresh still
    /// returns the old table that lists it.
    #[test]
    fn a_refresh_older_than_a_change_is_not_kept() {
        use super::super::constants::SHARED_ARENA_BASE as A;
        use super::{ArenaGuard, GuestMemory};
        use std::sync::{Arc, OnceLock, atomic::{AtomicU32, Ordering}};
        let cell: Arc<OnceLock<Arc<GuestMemory>>> = Arc::new(OnceLock::new());
        let calls = Arc::new(AtomicU32::new(0));
        let (c, n) = (cell.clone(), calls.clone());
        let gm = Arc::new(GuestMemory::alloc(0x1000));
        cell.set(gm.clone()).ok().unwrap();
        gm.guard_arena(ArenaGuard::new(Vec::new(), Box::new(move || {
            if n.fetch_add(1, Ordering::SeqCst) > 0 { return Some(Vec::new()); }
            // The first look reads the old table, which lists the block;
            // before it returns, the block is let go under the table's lock.
            c.get().unwrap().set_arena_holds(Vec::new());
            Some(vec![(A, A + 0x1000, true)])
        })));
        assert!(!gm.arena_allows(A, 4, true), "the change came after the look: the old table is not used");
        assert!(!gm.arena_allows(A, 4, true), "nor kept");
        assert_eq!(calls.load(Ordering::SeqCst), 2, "the second call looked again");
    }

    /// Memory handed out again is zero, as OS/2 commits it: DosAllocMem
    /// after DosFreeMem does not show the old contents; fresh memory is
    /// not touched.
    #[test]
    fn reused_memory_is_zeroed() {
        use super::super::MutexExt;
        let l = Loader::new_mock();
        let a = l.alloc_zeroed(8192).unwrap();
        l.guest_write_bytes(a, &[0xAB; 8192]).unwrap();
        assert!(l.shared.mem_mgr.lock_or_recover().free(a));
        // The same block again, cleared.
        let b = l.alloc_zeroed(5000).unwrap();
        assert_eq!(b, a);
        assert!(l.guest_slice_mut(b, 8192).unwrap().to_vec().iter().all(|&x| x == 0));
        assert_eq!(l.shared.mem_mgr.lock_or_recover().alloc_reporting(4096).map(|r| r.1), Some(0), "fresh memory");
        // DosAllocMem the same way.
        l.guest_write_bytes(b, &[0xCD; 16]).unwrap();
        assert!(l.shared.mem_mgr.lock_or_recover().free(b));
        assert_eq!(l.dos_alloc_mem(0x3000, 16, super::super::constants::PAG_COMMIT | super::super::constants::PAG_READ | super::super::constants::PAG_WRITE), 0);
        let c = l.guest_read::<u32>(0x3000).unwrap();
        assert_eq!(c, b);
        assert!(l.guest_slice_mut(c, 16).unwrap().to_vec().iter().all(|&x| x == 0));
    }

    #[test]
    fn test_mock_guest_read_write_u32() {
        let loader = Loader::new_mock();
        loader.guest_write::<u32>(0x1100, 0xDEAD_BEEF).unwrap();
        assert_eq!(loader.guest_read::<u32>(0x1100), Some(0xDEAD_BEEF));
    }

    #[test]
    fn test_mock_guest_read_write_u8_u16() {
        let loader = Loader::new_mock();
        loader.guest_write::<u8>(0x1200, 0x42).unwrap();
        loader.guest_write::<u16>(0x1202, 0x1234).unwrap();
        assert_eq!(loader.guest_read::<u8>(0x1200), Some(0x42));
        assert_eq!(loader.guest_read::<u16>(0x1202), Some(0x1234));
    }

    #[test]
    fn test_mock_guest_write_bytes_and_read_back() {
        let loader = Loader::new_mock();
        let data = b"Hello, OS/2!";
        loader.guest_write_bytes(0x1300, data).unwrap();
        for (i, &b) in data.iter().enumerate() {
            assert_eq!(loader.guest_read::<u8>(0x1300 + i as u32), Some(b));
        }
    }

    #[test]
    fn test_mock_guest_slice_mut() {
        let loader = Loader::new_mock();
        {
            let mut s = loader.guest_slice_mut(0x1400, 4).unwrap();
            s.copy_from_slice(&[0x01, 0x02, 0x03, 0x04]);
        }
        // Little-endian: bytes [01 02 03 04] → u32 0x04030201
        assert_eq!(loader.guest_read::<u32>(0x1400), Some(0x0403_0201));
    }

    /// Two writable views of the same bytes may live at once (code review
    /// 2026-12-08: no `&mut [u8]` is made, so they do not alias); each
    /// copies in and out, a longer source is cut, a reader fills one.
    #[test]
    fn overlapping_guest_slices_copy_in_and_out() {
        let loader = Loader::new_mock();
        let mut a = loader.guest_slice_mut(0x1500, 8).unwrap();
        let mut b = loader.guest_slice_mut(0x1504, 8).unwrap();
        a.fill(0x11);
        b.copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        assert_eq!(a.to_vec(), [0x11, 0x11, 0x11, 0x11, 1, 2, 3, 4]);
        assert_eq!((b.len(), b.is_empty()), (8, false));
        let mut src: &[u8] = &[9; 8];
        a.read_exact_from(&mut src).unwrap();
        assert_eq!(b.to_vec(), [9, 9, 9, 9, 5, 6, 7, 8]);
        let mut short: &[u8] = &[1, 2];
        assert!(a.read_exact_from(&mut short).is_err(), "too few bytes");
    }

    /// A NULL pointer, or a field of a structure at NULL, has no memory at
    /// it, at any accessor; no bytes there are no access.
    #[test]
    fn nothing_is_at_null() {
        let l = Loader::new_mock();
        for at in [0, 4, 0xFFF] {
            assert_eq!((l.guest_read::<u32>(at), l.guest_read_bytes(at, 2)), (None, None), "{at:#x}");
            assert_eq!((l.guest_write::<u32>(at, 1), l.guest_write_bytes(at, b"ab")), (None, None), "{at:#x}");
            assert!(l.guest_slice_mut(at, 4).is_none() && !l.guest_output_ok(at, 4), "{at:#x}");
        }
        assert_eq!(l.guest_read_bytes(0, 0), Some(Vec::new()));
        assert_eq!(l.guest_write_bytes(0, b""), Some(()));
        assert_eq!(l.guest_read::<u32>(super::super::constants::PAGE_SIZE), Some(0));
    }

    #[test]
    fn test_mock_guest_oob_read_returns_none() {
        let loader = Loader::new_mock();
        let end = super::super::constants::GUEST_MEM_SIZE; // new_mock allocates all of guest memory
        assert!(loader.guest_read::<u8>(end - 1).is_some());   // last valid byte
        assert!(loader.guest_read::<u8>(end).is_none());        // one past end
        assert!(loader.guest_read::<u32>(end - 3).is_none());   // u32 straddles end
        assert!(loader.guest_write::<u32>(end - 3, 0).is_none());
    }

    #[test]
    fn test_mock_read_guest_string_null_terminated() {
        let loader = Loader::new_mock();
        loader.guest_write_bytes(0x1500, b"OS/2 Warp\0extra").unwrap();
        assert_eq!(loader.read_guest_string(0x1500), "OS/2 Warp");
    }

    #[test]
    fn window_text_is_read_past_4096_bytes() {
        let loader = Loader::new_mock();
        let long = "x".repeat(10_000);
        loader.guest_write_bytes(0x10000, format!("{long}\0").as_bytes()).unwrap();
        assert_eq!(loader.read_guest_string(0x10000).len(), 4096, "other strings stop at 4 KB");
        assert_eq!(loader.read_window_text(0x10000, 437), long);
    }

    #[test]
    fn a_c_string_next_to_protected_memory_is_found() {
        use super::super::constants::PAGING_HIGH_BASE;
        let loader = Loader::new_mock();
        // The last bytes of the allocator, before the paging blocks.
        let at = PAGING_HIGH_BASE - 6;
        loader.guest_write_bytes(at, b"hello\0").unwrap();
        assert_eq!(loader.guest_cstr(at, 1 << 20).as_deref(), Some(&b"hello"[..]));
        loader.guest_write_bytes(at, b"hellos").unwrap();
        assert_eq!(loader.guest_cstr(at, 1 << 20), None, "no NUL before it");
        loader.guest_write_bytes(0x1500, b"abcdef\0").unwrap();
        assert_eq!(loader.guest_cstr(0x1500, 5), None, "longer than the limit");
        assert_eq!(loader.guest_cstr(0x1500, 6).as_deref(), Some(&b"abcdef"[..]));
    }

    #[test]
    fn test_mock_read_guest_string_oob_ptr() {
        let loader = Loader::new_mock();
        // Pointer past the end of memory → empty string, no panic
        assert_eq!(loader.read_guest_string(2 * 1024 * 1024), "");
    }

    /// ADR-0193 rule 6, enforced: no guest write in Warpine's sources drops
    /// its result unless the line, or the two above it, says why it is
    /// best effort (round five's K1 converted the rest).
    #[test]
    fn no_guest_write_drops_its_result_without_a_reason() {
        fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() { walk(&p, out); continue; }
                if p.extension().is_none_or(|x| x != "rs") { continue; }
                let text = std::fs::read_to_string(&p).unwrap();
                let lines: Vec<&str> = text.lines().collect();
                // The pattern in pieces, so this test does not find itself.
                let (drop, write) = (["let _", " ="].concat(), ["guest", "_write"].concat());
                for (k, l) in lines.iter().enumerate() {
                    // The statement after each `let _ =`, up to its `;`.
                    let dropped = l.match_indices(drop.as_str())
                        .any(|(at, _)| l[at..].split(';').next().is_some_and(|stmt| stmt.contains(write.as_str())));
                    if !dropped { continue; }
                    let reason = lines[k.saturating_sub(2)..=k].iter().any(|l| l.contains("best effort"));
                    if !reason { out.push(format!("{}:{}", p.display(), k + 1)); }
                }
            }
        }
        let mut bare = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut bare);
        assert!(bare.is_empty(), "guest writes dropping their result without a reason: {bare:#?}");
    }

}
