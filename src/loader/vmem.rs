// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Page states of the memory a program allocates (ADR-0114).
//!
//! `DosAllocMem` reserves pages and, with `PAG_COMMIT`, commits them with
//! the access it asks for; `DosSetMem` commits, decommits and changes the
//! access of pages; `DosQueryMem` reports them; `DosFreeMem` gives them
//! back (Control Program Programming Reference). A page's state lives in
//! a [`PageMap`] region and in its entry of the process tables
//! (`paging.rs`), which every thread of the process shares:
//! - committed with write access: present and writable;
//! - committed, read or execute access only: present, read-only;
//! - reserved (not committed), or a guard page: not present.
//!
//! A guard page touched loses its guard and raises
//! `XCPT_GUARD_PAGE_VIOLATION` (continuable); a reserved or read-only page
//! touched the wrong way raises `XCPT_ACCESS_VIOLATION`. Memory a program
//! allocates with `DosAllocMem` has these states; the allocator's other
//! blocks (Warpine's own allocations) are present and writable while
//! allocated, and free pages are not present (`sync_allocations`).
//!
//! When a page loses access, other vCPUs may still hold the old entry in
//! their TLB: [`super::Loader::flush_tlbs`] counts an epoch up and kicks
//! every vCPU, and each reloads CR3 before it runs guest code again.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use super::constants::*;
use super::mutex_ext::MutexExt;
pub use super::page_map::*;
use super::paging::{process_pte, process_pte_at};
use log::debug;

/// The flags `DosAllocMem` takes.
const ALLOC_FLAGS: u32 = FPERM | PAG_GUARD | PAG_COMMIT | OBJ_TILE | OBJ_ANY;
/// `DosQueryMem`'s flags for memory in use but out of the program's
/// reach: reserved (not `PAG_FREE`), not committed, no access (Warpine's
/// own choice for its supervisor-only areas, unverified).
const RESERVED_NO_ACCESS: u32 = 0;

/// An LX object's write flag (IBM's LX format description: `OBJWRITE`).
pub const LX_OBJECT_WRITE: u32 = 0x0002;
/// An LX object's execute flag (`OBJEXEC`).
pub const LX_OBJECT_EXEC: u32 = 0x0004;
/// `OBJBIGDEF`: a 32-bit object; without it the object is 16-bit.
pub const LX_OBJECT_BIG: u32 = 0x2000;

/// The main thread's stack (thread 1): from `bottom` up to `top`, the
/// entry ESP, in the program's stack object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MainStack {
    pub bottom: u32,
    pub top: u32,
    /// The bytes committed at the top when the program starts (a WE
    /// program's `stack_commit`, ADR-0180 addendum part 14); 0: one page,
    /// as for every other stack.
    pub commit: u32,
}

impl MainStack {
    /// The stack of a program whose stack object (`object_base`,
    /// `object_bytes`) has the entry ESP at `top` and whose header gives
    /// `stack_size` (`STACKSIZE`): the `stack_size` bytes below `top`,
    /// not below the object. None: no stack size, or a `top` outside
    /// the object.
    pub fn of(object_base: u32, object_bytes: u32, top: u32, stack_size: u32) -> Option<Self> {
        let object_end = u64::from(object_base) + u64::from(object_bytes);
        if stack_size == 0 || top <= object_base || u64::from(top) > object_end {
            return None;
        }
        Some(Self { bottom: top.saturating_sub(stack_size).max(object_base), top, commit: 0 })
    }

    /// The whole pages of the stack that can be sparse: from the first
    /// page above the bottom (a page shared with the object's data stays
    /// committed) through the page that holds the entry ESP. `(base,
    /// bytes)`; no bytes when there are none.
    /// This stack with `commit` bytes committed at its top at the start.
    pub fn committing(self, commit: u32) -> Self {
        Self { commit, ..self }
    }

    pub fn sparse_pages(&self) -> (u32, u32) {
        let up = |a: u32| a.div_ceil(PAGE_SIZE).saturating_mul(PAGE_SIZE);
        let base = up(self.bottom);
        // The page holding the bytes just below the entry ESP.
        let end = up(self.top);
        (base, end.saturating_sub(base))
    }
}

/// The pages of `objects` (`(base, bytes, LX flags)`) that are read-only:
/// those of an object without the write flag, but for a page it shares
/// with a writable object.
pub fn read_only_pages(objects: &[(u32, u32, u32)]) -> Vec<u32> {
    let pages = |base: u32, bytes: u32| {
        let first = base / PAGE_SIZE;
        // At most the last page of the 32-bit space.
        const PAGES_IN_4GB: u64 = 1 << 20;
        let end = (u64::from(base) + u64::from(bytes)).div_ceil(u64::from(PAGE_SIZE)).min(PAGES_IN_4GB) as u32;
        first..end.max(first)
    };
    let writable: Vec<_> = objects.iter().filter(|o| o.2 & LX_OBJECT_WRITE != 0).map(|o| pages(o.0, o.1)).collect();
    let mut out: Vec<u32> = objects.iter().filter(|o| o.2 & LX_OBJECT_WRITE == 0)
        .flat_map(|o| pages(o.0, o.1))
        .filter(|p| !writable.iter().any(|w| w.contains(p)))
        .map(|p| p * PAGE_SIZE)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Commit those of the `cb` bytes at `at` that `query` (an address and a
/// length: the run in one state, and its flags) tells as reserved, with
/// `commit`. False when some are free or cannot be committed.
pub(crate) fn commit_missing(mut at: u64, cb: u32, query: impl Fn(u64, u32) -> (u32, u32), commit: impl Fn(u64, u32) -> u32) -> bool {
    let end = at + u64::from(cb);
    // Another thread may commit a page of a run first (two blocks share
    // one): looked at again, once for each page there may be.
    let mut again = cb / PAGE_SIZE + 2;
    while at < end {
        let (run, flags) = query(at, (end - at) as u32);
        if flags & PAG_FREE != 0 || run == 0 { return false; }
        let next = ((at & !u64::from(PAGE_SIZE - 1)) + u64::from(run)).min(end);
        if flags & PAG_COMMIT == 0 {
            match commit(at, (next - at) as u32) {
                NO_ERROR => {}
                ERROR_ACCESS_DENIED if again > 0 => { again -= 1; continue; }
                _ => return false,
            }
        }
        at = next;
    }
    true
}

/// TLB shootdowns (ADR-0114 addendum): when pages lose access, the call
/// that took it away returns only once no vCPU can still reach them
/// through a stale TLB entry. Each vCPU says whether it is in guest code
/// and the epoch its TLB was last flushed for; [`TlbSync::shoot_down`]
/// counts the epoch up, and its caller kicks every vCPU and waits.
#[derive(Debug, Default)]
pub struct TlbSync {
    epoch: AtomicU64,
    vcpus: Mutex<Vec<Weak<VcpuTlb>>>,
}

/// One vCPU's side of [`TlbSync`].
#[derive(Debug, Default)]
pub struct VcpuTlb {
    in_guest: AtomicBool,
    seen: AtomicU64,
}

/// How long a shootdown waits for the vCPUs before it gives up with a
/// warning: a kicked vCPU leaves guest code within microseconds.
pub const SHOOTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

impl TlbSync {
    /// A new vCPU, clean for the current epoch.
    pub fn register(&self) -> Arc<VcpuTlb> {
        let vcpu = Arc::new(VcpuTlb { in_guest: AtomicBool::new(false), seen: AtomicU64::new(self.current()) });
        let mut vcpus = self.vcpus.lock_or_recover();
        vcpus.retain(|v| v.strong_count() > 0);
        vcpus.push(Arc::downgrade(&vcpu));
        vcpu
    }

    /// The current epoch.
    pub fn current(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    /// `vcpu` is about to enter guest code: the epoch its TLB must be
    /// clean for. Marked in guest code first, so that a shootdown counting
    /// the epoch up after this either is seen here or waits for the vCPU.
    pub fn enter(&self, vcpu: &VcpuTlb) -> u64 {
        vcpu.in_guest.store(true, Ordering::SeqCst);
        self.current()
    }

    /// `vcpu`'s TLB is clean for `epoch` (flushed, or nothing changed).
    pub fn clean(vcpu: &VcpuTlb, epoch: u64) {
        vcpu.seen.store(epoch, Ordering::SeqCst);
    }

    /// `vcpu` left guest code.
    pub fn leave(vcpu: &VcpuTlb) {
        vcpu.in_guest.store(false, Ordering::SeqCst);
    }

    /// Count the epoch up: the one every vCPU must reach.
    pub fn shoot_down(&self) -> u64 {
        self.epoch.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Wait until every vCPU is out of guest code or clean for `epoch`;
    /// false when `timeout` passed first.
    pub fn wait(&self, epoch: u64, timeout: Duration) -> bool {
        let vcpus: Vec<Arc<VcpuTlb>> = self.vcpus.lock_or_recover().iter().filter_map(Weak::upgrade).collect();
        let start = Instant::now();
        let mut spins = 0u32;
        loop {
            let reached = |v: &Arc<VcpuTlb>| !v.in_guest.load(Ordering::SeqCst) || v.seen.load(Ordering::SeqCst) >= epoch;
            if vcpus.iter().all(reached) {
                return true;
            }
            if start.elapsed() >= timeout {
                return false;
            }
            spins += 1;
            if spins < 64 { std::thread::yield_now() } else { std::thread::sleep(Duration::from_micros(50)) }
        }
    }
}

impl super::SharedState {
    /// Take pages out of every vCPU's TLB (ADR-0114 addendum): count the
    /// epoch up, kick every vCPU out of guest code and wait until each has
    /// flushed or left it. False when one did not within
    /// `SHOOTDOWN_TIMEOUT`: it may still reach the pages, so memory that
    /// another process could be given must not be let go (security review
    /// 2026-12-08, `unmap_arena_blocks`). The vCPU flushes before it next
    /// enters guest code all the same.
    #[must_use = "false: a vCPU may still reach the pages"]
    pub(crate) fn shoot_down_tlbs(&self) -> bool {
        let epoch = self.tlb.shoot_down();
        self.threads.table.lock_or_recover().kick_all_but(0);
        let done = self.tlb.wait(epoch, SHOOTDOWN_TIMEOUT);
        if !done {
            log::warn!("TLB shootdown: a vCPU did not leave guest code within {SHOOTDOWN_TIMEOUT:?}");
        }
        done
    }
}

/// `DosQueryMemState`'s state of pages with `DosQueryMem`'s `flags`:
/// committed memory is present and swappable, any other not paged in.
pub(crate) fn mem_state(flags: u32) -> u32 {
    const PAG_PRESENT: u32 = 0x0001;
    const PAG_SWAPPABLE: u32 = 0x0020;
    const PAG_NPOUT: u32 = 0x0000;
    if flags & PAG_COMMIT != 0 { PAG_PRESENT | PAG_SWAPPABLE } else { PAG_NPOUT }
}

impl super::Loader {
    /// Write `changes` into the process tables, which are written first if
    /// no thread has run yet (a program's objects are protected before
    /// its first thread exists).
    fn apply_page_changes(&self, changes: &[Change]) {
        if changes.is_empty() {
            return;
        }
        self.ensure_process_tables();
        // The allocator's changes first, so that these come after them.
        self.apply_pending_allocations();
        for &(addr, access) in changes {
            if let Some(at) = process_pte_at(addr) {
                self.system_write::<u64>(at, process_pte(addr, access));
            }
        }
    }

    /// Bring the allocator's pages into the process tables: allocated
    /// pages present and writable, freed pages not present (ADR-0114,
    /// phase 4). Pages of `DosAllocMem` regions keep their own states.
    /// Before the process has its page tables this only drops the record.
    pub(crate) fn sync_allocations(&self) {
        if !self.shared.alloc_pending.load(Ordering::Acquire) {
            // Nothing new; but a batch another thread took (which clears
            // the flag) may still be being written: wait for it, so the
            // tables hold every change made before this call.
            drop(self.shared.pte_sync.lock_or_recover());
            return;
        }
        if !self.shared.process_tables_ready.load(Ordering::Acquire) {
            self.shared.mem_mgr.lock_or_recover().take_pending();
            return;
        }
        self.apply_pending_allocations();
    }

    /// The allocator's pending changes into the process tables. Frees do
    /// not flush other vCPUs' TLBs (Warpine frees often, a callback's
    /// scratch memory): a stale entry only lets another thread reach
    /// memory just freed; the freeing thread flushes its own
    /// (`managers::take_freed_here`).
    fn apply_pending_allocations(&self) {
        // Taken and written as one: another thread's batch must not be
        // written between them (`SharedState::pte_sync`).
        let _ordered = self.shared.pte_sync.lock_or_recover();
        let pending = self.shared.mem_mgr.lock_or_recover().take_pending();
        if pending.is_empty() {
            return;
        }
        let writes: Vec<(u32, u64)> = {
            let vmem = self.shared.vmem.lock_or_recover();
            pending.iter()
                .flat_map(|&(addr, size, allocated)| (0..size / PAGE_SIZE).map(move |i| (addr + i * PAGE_SIZE, allocated)))
                .filter(|&(page, _)| !vmem.contains(page))
                .filter_map(|(page, allocated)| {
                    // A module's code object is executable (ADR-0131).
                    let access = if allocated { PageAccess::ReadWrite.with_exec(vmem.executable(page)) } else { PageAccess::None };
                    process_pte_at(page).map(|at| (at, process_pte(page, access)))
                })
                .collect()
        };
        for (at, entry) in writes {
            self.system_write::<u64>(at, entry);
        }
    }

    /// Whether a call may read and write for the program on the page at
    /// `page`, whose process-table entry is not present: not where the
    /// program only reserved memory, nor where it has none. The program
    /// traps there; a call that went on would reach what lies behind, its
    /// other blocks and its threads' stacks (ADR-0244).
    pub(crate) fn absent_page_serves(&self, page: u32) -> bool {
        if !self.shared.process_tables_ready.load(Ordering::Acquire) { return true; }
        // NULL, and the small numbers a wrong pointer often is.
        if page < PAGE_SIZE { return false; }
        if let Some(takes) = self.shared.vmem.lock_or_recover().serves_a_call(page) { return takes; }
        let pool = self.shared.we_pool.load(Ordering::Acquire) && (WE_POOL_BASE..WE_POOL_ALLOC_END).contains(&page);
        let memory = if pool { &self.shared.pool_mgr } else { &self.shared.mem_mgr };
        !memory.lock_or_recover().is_free(page)
    }

    /// Whether `addr` is an allocated page whose process-table entry is
    /// present now (a fault there came before this vCPU saw the
    /// allocation: run the instruction again).
    pub(crate) fn allocated_and_present(&self, addr: u32) -> bool {
        self.sync_allocations();
        let allocated = self.shared.mem_mgr.lock_or_recover().contains(addr);
        allocated && process_pte_at(addr)
            .and_then(|at| self.system_read::<u64>(at))
            .is_some_and(|e| e & 1 != 0)
    }

    /// Make every vCPU drop the TLB entries of pages that lost access:
    /// count the epoch up and kick them; each reloads CR3 before it runs
    /// guest code again (`vcpu.rs`).
    ///
    /// The pages stay this process's own (a change of access, or memory
    /// its allocator keeps), so a vCPU that did not flush in time is only
    /// warned of (`shoot_down_tlbs`).
    pub(crate) fn flush_tlbs(&self) {
        let _ = self.shared.shoot_down_tlbs();
    }

    /// DosAllocMem (ordinal 299): reserve `cb` bytes, committed with
    /// `PAG_COMMIT`, with the access of `flag`; `*ppb` gets the address.
    pub fn dos_alloc_mem(&self, ppb: u32, cb: u32, flag: u32) -> u32 {
        debug!("DosAllocMem(ppb=0x{ppb:08X}, cb=0x{cb:08X}, flag=0x{flag:X})");
        self.alloc_mem_with(cb, flag, |addr| self.guest_write::<u32>(ppb, addr).is_some())
    }

    /// Whether `DosAllocMem`'s `cb` and `flag` are ones it takes.
    pub(crate) fn alloc_mem_args_valid(cb: u32, flag: u32) -> bool {
        !(cb == 0 || flag & !ALLOC_FLAGS != 0 || flag & FPERM == 0 || flag & PAG_GUARD != 0 && flag & PAG_COMMIT == 0)
    }

    /// `DosAllocMem`'s work: the block's address goes to `place`, which
    /// writes it where the caller asked (a 32-bit place, or a WE program's
    /// 8-byte one raised to the window, `we_ext.rs`); false from it frees
    /// the block again.
    pub(crate) fn alloc_mem_with(&self, cb: u32, flag: u32, place: impl FnOnce(u32) -> bool) -> u32 {
        if !Self::alloc_mem_args_valid(cb, flag) {
            return ERROR_INVALID_PARAMETER;
        }
        // Committed memory is zero (a reused block is cleared). OBJ_ANY in a
        // WE process: its high-memory pool (ADR-0187), whose address the
        // WE call returns as the window's, above 4 GB.
        let from_pool = flag & OBJ_ANY != 0 && self.shared.we_pool.load(std::sync::atomic::Ordering::Acquire);
        let Some(addr) = (if from_pool { self.pool_alloc_zeroed(cb) } else { self.alloc_zeroed(cb) }) else {
            return ERROR_NOT_ENOUGH_MEMORY;
        };
        if !place(addr) {
            if from_pool { self.shared.pool_mgr.lock_or_recover().free(addr); } else { self.shared.mem_mgr.lock_or_recover().free(addr); }
            return ERROR_INVALID_PARAMETER;
        }
        let size = cb.div_ceil(PAGE_SIZE) * PAGE_SIZE;
        let changes = self.shared.vmem.lock_or_recover().allocate(addr, size, flag);
        self.apply_page_changes(&changes);
        // A page of a block freed before may still be in a TLB, writable.
        if changes.iter().any(|c| c.1 != PageAccess::ReadWrite) {
            self.flush_tlbs();
        }
        debug!("  -> allocated at 0x{addr:08X}");
        NO_ERROR
    }

    /// Make the read-only objects of a loaded module read-only (ADR-0114)
    /// and its executable objects executable (ADR-0131; every other page
    /// is not): `objects` are `(base, bytes, LX flags)`, after the fixups
    /// are in. Its executable objects report `PAG_EXECUTE` (`DosQueryMem`).
    pub(crate) fn protect_objects(&self, objects: &[(u32, u32, u32)]) {
        let mut code = std::collections::BTreeSet::new();
        {
            let mut vmem = self.shared.vmem.lock_or_recover();
            for &(base, bytes, _) in objects.iter().filter(|o| o.2 & LX_OBJECT_EXEC != 0) {
                vmem.mark_executable(base, bytes);
                let first = base & !(PAGE_SIZE - 1);
                let end = (u64::from(base) + u64::from(bytes)).div_ceil(u64::from(PAGE_SIZE)) * u64::from(PAGE_SIZE);
                code.extend((u64::from(first)..end).step_by(PAGE_SIZE as usize).map(|p| p as u32));
            }
        }
        let read_only: std::collections::BTreeSet<u32> = read_only_pages(objects).into_iter().collect();
        let changes: Vec<Change> = read_only.union(&code).copied()
            .filter(|&p| process_pte_at(p).is_some())
            .map(|p| {
                let access = if read_only.contains(&p) { PageAccess::Read } else { PageAccess::ReadWrite };
                (p, access.with_exec(code.contains(&p)))
            }).collect();
        self.apply_page_changes(&changes);
        // A module loaded while threads run may reuse pages a TLB holds
        // writable.
        if !changes.is_empty() {
            self.flush_tlbs();
        }
    }

    /// Make the LDT tiles of a loaded module's executable objects 16-bit
    /// code (execute/read) descriptors: `DosFlatToSel` of a code address
    /// then gives a selector a far return or jump can load, as on OS/2,
    /// where emx's and LIBCn's Far16 thunk (`_libc_thunk1`) returns to its
    /// own 16-bit stub that way. Only tiles an executable object starts or
    /// covers and no other object of the module shares; `objects` as for
    /// [`protect_objects`].
    pub(crate) fn set_code_tiles(&self, objects: &[(u32, u32, u32)]) {
        for &(base, bytes, flags) in objects {
            if flags & LX_OBJECT_EXEC == 0 || base % TILE_SIZE != 0 || bytes == 0 { continue; }
            let end = u64::from(base) + u64::from(bytes);
            for tile in (u64::from(base)..end).step_by(TILE_SIZE as usize) {
                let tile_end = tile + u64::from(TILE_SIZE);
                let shared = objects.iter().any(|&(b, n, f)| f & LX_OBJECT_EXEC == 0
                    && u64::from(b) < tile_end && u64::from(b) + u64::from(n) > tile);
                if !shared && tile < u64::from(GUEST_MEM_SIZE) { self.set_ldt_tile(tile as u32, 0xFFFF, true); }
            }
        }
    }

    /// Free a module's objects (from the allocator): their pages are
    /// present and writable again before the memory can be handed out,
    /// and the whole tiles they held data tiles again (`set_code_tiles`).
    pub(crate) fn free_module_objects(&self, bases: impl IntoIterator<Item = u32>) {
        for base in bases {
            self.forget_thread_local(base);
            {
                let mut vmem = self.shared.vmem.lock_or_recover();
                vmem.forget_executable(base);
                // What `DosSetMem` made of it (`track_object`).
                vmem.free(base);
            }
            let size = self.shared.mem_mgr.lock_or_recover().block_size(base);
            if let Some(size) = size {
                self.forget_thread_end_routines(base, size);
                let changes: Vec<Change> = (0..size / PAGE_SIZE).map(|i| (base + i * PAGE_SIZE, PageAccess::ReadWrite)).collect();
                self.apply_page_changes(&changes);
                if base % TILE_SIZE == 0 {
                    for tile in (base..base.saturating_add(size)).step_by(TILE_SIZE as usize) {
                        if tile.saturating_add(TILE_SIZE) <= base.saturating_add(size) { self.set_ldt_tile(tile, 0xFFFF, false); }
                    }
                }
            }
            self.shared.mem_mgr.lock_or_recover().free(base);
        }
    }

    /// Make the thread stack of `size` bytes at `base` sparse (ADR-0114).
    pub(crate) fn sparse_thread_stack(&self, base: u32, size: u32) {
        self.sparse_stack_committing(base, size, 0);
    }

    /// `sparse_thread_stack` with `commit` bytes at its top committed (0:
    /// one page).
    fn sparse_stack_committing(&self, base: u32, size: u32, commit: u32) {
        let size = size.div_ceil(PAGE_SIZE) * PAGE_SIZE;
        let pages = commit.div_ceil(PAGE_SIZE).max(1) as usize;
        let changes = self.shared.vmem.lock_or_recover().allocate_stack_committing(base, size, pages);
        self.apply_page_changes(&changes);
        // The pages may have been present and writable before (a stack of
        // an ended thread, say): a TLB may still hold them so.
        if changes.iter().any(|c| c.1 != PageAccess::ReadWrite) {
            self.flush_tlbs();
        }
    }

    /// Thread 1's stack (ADR-0114): its bounds in the TIB, and its pages
    /// sparse as other threads' stacks are (`allocate_stack`). A stack too
    /// small to be sparse is left committed.
    pub(crate) fn sparse_main_stack(&self, stack: MainStack) {
        self.write_out::<u32>(TIB_BASE + TIB_PSTACK_OFFSET, stack.bottom);
        self.write_out::<u32>(TIB_BASE + TIB_PSTACKLIMIT_OFFSET, stack.top);
        let (base, bytes) = stack.sparse_pages();
        if bytes != 0 {
            self.sparse_stack_committing(base, bytes, stack.commit);
        }
    }

    /// The page states `DosFreeMem` gives up with the block at `pb`.
    pub(crate) fn free_page_states(&self, pb: u32) {
        let changes = self.shared.vmem.lock_or_recover().free(pb);
        if let Some(changes) = changes {
            self.apply_page_changes(&changes);
        }
    }

    /// DosSetMem (ordinal 305): commit, decommit, or change the access of
    /// `cb` bytes at `pb`, in one memory object: a block of the program's,
    /// a shared one (`arena_set_mem`) or an object of a module.
    pub fn dos_set_mem(&self, pb: u32, cb: u32, flag: u32) -> u32 {
        debug!("  DosSetMem(pb=0x{pb:08X}, cb=0x{cb:X}, flag=0x{flag:X})");
        if let Some(rc) = self.arena_set_mem(pb, cb, flag) { return rc; }
        // Shared memory without a session's arena: never decommitted.
        if flag & PAG_DECOMMIT != 0 && self.shared.shmem_mgr.lock_or_recover().containing(pb).is_some() {
            return ERROR_ACCESS_DENIED;
        }
        self.track_object(pb);
        // Newly committed pages are cleared under the same lock as the
        // change: once it is let go, another thread may free the block and
        // be given the address again (ADR-0193 rule 1). Guest writes take
        // no SharedState lock.
        let mut vmem = self.shared.vmem.lock_or_recover();
        // Not Warpine's own blocks (a thread's stack, its TIB; ADR-0193 rule
        // 3), checked in the same hold as the change (nothing takes the
        // vmem lock under mem_mgr's).
        if vmem.query(pb, 1).is_some() && self.shared.mem_mgr.lock_or_recover().in_warpine_block(pb) {
            return ERROR_INVALID_ADDRESS;
        }
        let outcome = match vmem.set(pb, cb, flag) {
            None => return ERROR_INVALID_ADDRESS,
            Some(Err(e)) => return e,
            Some(Ok(o)) => o,
        };
        // Pages of the program's own, zeroed in the same hold: not by a
        // call's write for it, which looks at the page states itself.
        for &page in &outcome.committed {
            if self.shared.guest_mem.write_bytes(page, &[0u8; PAGE_SIZE as usize]).is_none() {
                log::warn!("a page committed at {page:#x} lies outside guest memory");
            }
        }
        drop(vmem);
        self.apply_page_changes(&outcome.changes);
        if outcome.downgrade {
            self.flush_tlbs();
        }
        NO_ERROR
    }

    /// Track the pages of the memory object at `pb` that `DosAllocMem` did
    /// not allocate (an object of the program's or a DLL's), as they are
    /// now, so that `DosSetMem` can change them. Nothing for free memory
    /// and Warpine's own.
    fn track_object(&self, pb: u32) {
        if self.shared.vmem.lock_or_recover().contains(pb) { return; }
        let of_program = || {
            let dlls = self.shared.dll_mgr.lock_or_recover();
            dlls.exe_objects.iter().copied().find(|&(base, size)| pb >= base && pb - base < size.next_multiple_of(PAGE_SIZE))
        };
        let block = {
            let memory = self.shared.mem_mgr.lock_or_recover();
            memory.block_at(pb).filter(|_| !memory.in_warpine_block(pb))
        };
        let of_block = block.is_some();
        let Some((object, size)) = block.or_else(of_program) else { return };
        let stop = u64::from(object) + u64::from(size);
        // Not the program's stack, which lies in one of its objects.
        let base = self.shared.vmem.lock_or_recover().end_before(pb).and_then(|end| u32::try_from(end).ok()).unwrap_or(0).max(object);
        let mut runs = Vec::new();
        let mut at = base;
        while u64::from(at) < stop {
            let (bytes, flags) = self.query_untracked(at, (stop - u64::from(at)) as u32);
            runs.push((bytes, flags));
            let Some(next) = at.checked_add(bytes) else { break };
            at = next;
        }
        let mut vmem = self.shared.vmem.lock_or_recover();
        // Freed by another thread meanwhile: nothing to track.
        if of_block && self.shared.mem_mgr.lock_or_recover().block_size(object) != Some(size) { return; }
        vmem.adopt(base, &runs);
    }

    /// Commit the pages of the `cb` bytes at `pb` that are not (a sparse
    /// suballocation pool's, `DOSSUB_SPARSE_OBJ`). False when some cannot be.
    pub(crate) fn commit_missing(&self, pb: u32, cb: u32) -> bool {
        commit_missing(u64::from(pb), cb, |at, n| self.query_mem_low(at as u32, n), |at, n| self.dos_set_mem(at as u32, n, PAG_COMMIT | PAG_DEFAULT))
    }

    /// DosQueryMem (ordinal 306): the size of the run of pages at `pb`
    /// (at most `*pcb` bytes) with the same state, into `*pcb`, and their
    /// flags into `*pflag`.
    pub fn dos_query_mem(&self, pb: u32, pcb: u32, pflag: u32) -> u32 {
        debug!("  DosQueryMem(pb=0x{pb:08X})");
        let Some(cb) = self.guest_read::<u32>(pcb) else { return ERROR_INVALID_PARAMETER };
        if cb == 0 || !self.guest_output_ok(pcb, 4) || !self.guest_output_ok(pflag, 4) {
            return ERROR_INVALID_PARAMETER;
        }
        // Past the memory a program can have.
        if self.shared.guest_mem.region_end(pb).is_none() { return ERROR_INVALID_ADDRESS; }
        let (size, flags) = self.query_mem_low(pb, cb);
        debug!("  -> {size:#x} bytes, flags {flags:#x}");
        self.write_out::<u32>(pcb, size);
        self.write_out::<u32>(pflag, flags);
        NO_ERROR
    }

    /// The run of pages at `pb` below 4 GB in one state, at most `cb`
    /// bytes of it, and their flags (`DosQueryMem`'s answer).
    pub(crate) fn query_mem_low(&self, pb: u32, cb: u32) -> (u32, u32) {
        let tracked = self.shared.vmem.lock_or_recover().query(pb, cb);
        tracked.unwrap_or_else(|| self.query_untracked(pb, cb))
    }

    /// `WrpAllocMem(ppb, pcb, flag)` of a 32-bit program (WARPINE.48,
    /// ADR-0210 addendum 2026-12-20): `DosAllocMem` of `*pcb` bytes, a
    /// `ULONGLONG`; the size given, in whole pages, back to `*pcb`. No
    /// 32-bit program has room for 4 GB: `ERROR_NOT_ENOUGH_MEMORY`.
    pub fn wrp_alloc_mem(&self, ppb: u32, pcb: u32, flag: u32) -> u32 {
        let Some(cb) = self.guest_read::<u64>(pcb) else { return ERROR_INVALID_PARAMETER };
        // Both places are written, so apart (the size would overwrite
        // the block's address and leave it unnamed).
        // A 32-bit program's (a WE program's call: `we_exec.rs`): the
        // address takes 4 bytes, the size 8, and either may come first.
        let apart = if ppb < pcb { pcb - ppb >= 4 } else { ppb - pcb >= 8 };
        if !self.guest_output_ok(pcb, 8) || !apart { return ERROR_INVALID_PARAMETER; }
        let Ok(cb) = u32::try_from(cb) else { return ERROR_NOT_ENOUGH_MEMORY };
        let rc = self.dos_alloc_mem(ppb, cb, flag);
        if rc == NO_ERROR {
            // The size given, best effort: its place was writable above.
            let _ = self.guest_write::<u64>(pcb, u64::from(cb).next_multiple_of(u64::from(PAGE_SIZE)));
        }
        rc
    }

    /// `WrpSetMem(pb, pcb, flag)` of a 32-bit program (WARPINE.49):
    /// `DosSetMem` on `*pcb` bytes.
    pub fn wrp_set_mem(&self, pb: u32, pcb: u32, flag: u32) -> u32 {
        let Some(cb) = self.guest_read::<u64>(pcb) else { return ERROR_INVALID_PARAMETER };
        self.set_mem_low(pb, cb, flag)
    }

    /// `DosSetMem` below 4 GB with a 64-bit size.
    pub(crate) fn set_mem_low(&self, pb: u32, cb: u64, flag: u32) -> u32 {
        match u32::try_from(cb) {
            Ok(cb) => self.dos_set_mem(pb, cb, flag),
            // No block below 4 GB is that long.
            Err(_) if self.query_mem_low(pb, 1).1 & PAG_FREE == 0 => ERROR_CROSSES_OBJECT_BOUNDARY,
            Err(_) => ERROR_INVALID_ADDRESS,
        }
    }

    /// `WrpQueryMem(pb, pcb, pflag)` of a 32-bit program (WARPINE.50):
    /// `DosQueryMem` with its size a `ULONGLONG` at `pcb`.
    pub fn wrp_query_mem(&self, pb: u32, pcb: u32, pflag: u32) -> u32 {
        let Some(cb) = self.guest_read::<u64>(pcb).filter(|&cb| cb != 0) else { return ERROR_INVALID_PARAMETER };
        if !self.guest_output_ok(pcb, 8) || !self.guest_output_ok(pflag, 4) { return ERROR_INVALID_PARAMETER; }
        if self.shared.guest_mem.region_end(pb).is_none() { return ERROR_INVALID_ADDRESS; }
        // Below 4 GB no run is longer than a ULONG tells.
        let (size, flags) = self.query_mem_low(pb, u32::try_from(cb).unwrap_or(u32::MAX));
        if self.guest_write::<u64>(pcb, u64::from(size)).is_none() || self.guest_write::<u32>(pflag, flags).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        NO_ERROR
    }

    /// DosQueryMemState (DOSCALLS 307; the Toolkit's addendum, ordinal from
    /// bitwiseworks LIBCn's `dos.imp`, ADR-0175): the state of the pages
    /// from `pmem` (rounded down to a page), up to `*psize` bytes (rounded up),
    /// as `DosQueryMem` finds them — the first page's state, `*psize` set to
    /// the run of pages that share it. Committed memory is
    /// `PAG_PRESENT | PAG_SWAPPABLE`; reserved or free memory `PAG_NPOUT`
    /// (`PAG_INVALID`). Warpine's own (unverified): those two states, the
    /// run's length as the size. An address beyond guest memory is
    /// `ERROR_INVALID_ADDRESS`; an unreadable size or a zero one
    /// `ERROR_INVALID_PARAMETER`.
    pub fn dos_query_mem_state(&self, pmem: u32, psize: u32, pstate: u32) -> u32 {
        let Some(end) = self.shared.guest_mem.region_end(pmem) else { return ERROR_INVALID_ADDRESS };
        let Some(cb) = self.guest_read::<u32>(psize).filter(|&cb| cb != 0) else { return ERROR_INVALID_PARAMETER };
        let cb = cb.min(end - (pmem & !(PAGE_SIZE - 1)));
        let tracked = self.shared.vmem.lock_or_recover().query(pmem, cb);
        let (size, flags) = tracked.unwrap_or_else(|| self.query_untracked(pmem, cb));
        if self.guest_write::<u32>(psize, size).is_none() || self.guest_write::<u32>(pstate, mem_state(flags)).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
        NO_ERROR
    }

    /// Whether an exception no handler took goes on by default: a guard
    /// page violation, whose guard is gone (Control Program Reference).
    pub(crate) fn continues_by_default(&self, exc_report: u32) -> bool {
        self.guest_read::<u32>(exc_report.wrapping_add(ERR_NUM)) == Some(XCPT_GUARD_PAGE_VIOLATION)
    }

    /// `DosQueryMem` on memory `DosAllocMem` did not allocate: what the
    /// process tables say (after the allocator's pending changes), for the
    /// run of pages with the same entry: `PAG_FREE` for a page not present,
    /// read-only or writable committed memory otherwise (`PAG_EXECUTE` too
    /// in a module's executable object), `PAG_BASE` on the
    /// first page of an allocator block. Memory the process tables do not
    /// map (shared memory, Warpine's own areas) reads as committed and
    /// writable, a page at a time, `PAG_SHARED` in the shared arena.
    fn query_untracked(&self, pb: u32, cb: u32) -> (u32, u32) {
        if let Some(answer) = self.arena_query(pb, cb) {
            return answer;
        }
        self.sync_allocations();
        let first = pb & !(PAGE_SIZE - 1);
        let limit = cb.div_ceil(PAGE_SIZE).max(1);
        // A copy: the allocator's lock is held below, and the page states'
        // is not taken under it.
        let code = self.shared.vmem.lock_or_recover().code_only();
        let flags_at = |page: u32| -> Option<u32> {
            if !self.shared.process_tables_ready.load(Ordering::Acquire) {
                return None;
            }
            let entry = self.system_read::<u64>(process_pte_at(page)?)?;
            const PRESENT: u64 = 1 << 0;
            const WRITABLE: u64 = 1 << 1;
            let execute = if code.executable(page) { PAG_EXECUTE } else { 0 };
            Some(match (entry & PRESENT != 0, entry & WRITABLE != 0) {
                (false, _) => PAG_FREE,
                (true, false) => PAG_COMMIT | PAG_READ | execute,
                (true, true) => PAG_COMMIT | PAG_READ | PAG_WRITE | execute,
            })
        };
        // Warpine's supervisor-only areas (page tables, paging blocks, the
        // PDPTs; ADR-0113, 0115) are out of the program's reach: reserved,
        // without access, rather than committed and writable (security
        // review 2026-12-08).
        if super::paging::supervisor_only(first) {
            let run = (0..limit)
                .take_while(|&i| super::paging::supervisor_only(first.wrapping_add(i * PAGE_SIZE)))
                .count() as u32;
            return (run * PAGE_SIZE, RESERVED_NO_ACCESS);
        }
        let Some(state) = flags_at(first) else {
            let shared = if super::shared_arena::in_arena(pb) { PAG_SHARED } else { 0 };
            return (PAGE_SIZE.min(limit.saturating_mul(PAGE_SIZE)), PAG_COMMIT | PAG_READ | PAG_WRITE | shared);
        };
        let mem = self.shared.mem_mgr.lock_or_recover();
        // A run ends at the limit, at another state, or where the next
        // allocator block starts.
        let run = (0..limit)
            .take_while(|&i| {
                let page = first.wrapping_add(i * PAGE_SIZE);
                (i == 0 || mem.block_size(page).is_none()) && flags_at(page) == Some(state)
            })
            .count() as u32;
        let base = if state != PAG_FREE && mem.block_size(first).is_some() { PAG_BASE } else { 0 };
        (run * PAGE_SIZE, state | base)
    }

    /// A page fault at `addr` from guest code (a write when `write`): what
    /// it means, with the guard taken off a guard page. None: the page is
    /// in no tracked allocation.
    pub(crate) fn page_fault_kind(&self, addr: u32, write: bool, fetch: bool) -> Option<FaultKind> {
        if super::shared_arena::in_arena(addr) {
            return self.arena_fault(addr, write, fetch);
        }
        let (kind, changes) = self.shared.vmem.lock_or_recover().fault(addr, write, fetch)?;
        self.apply_page_changes(&changes);
        Some(kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u32 = 0x0300_0000;
    const RW: u32 = PAG_COMMIT | PAG_READ | PAG_WRITE;

    /// `WRP_OBJ_AREA` is a WE program's (ADR-0213 addendum): a 32-bit
    /// program's `DosAllocMem` refuses it as any bit it does not know.
    #[test]
    fn dos_alloc_mem_refuses_the_area_flag() {
        let l = crate::loader::Loader::new_mock();
        assert!(!crate::loader::Loader::alloc_mem_args_valid(0x1000, PAG_READ | PAG_WRITE | WRP_OBJ_AREA));
        l.guest_write::<u32>(0x9000, 0).unwrap();
        assert_eq!(l.dos_alloc_mem(0x9000, 0x1000, PAG_READ | PAG_WRITE | WRP_OBJ_AREA), ERROR_INVALID_PARAMETER);
        assert_eq!(l.guest_read::<u32>(0x9000), Some(0));
    }

    /// A shootdown waits for a vCPU in guest code until it is clean for
    /// the new epoch or has left guest code; vCPUs outside guest code and
    /// gone ones never hold it up (ADR-0114 addendum).
    #[test]
    fn a_tlb_shootdown_waits_for_every_vcpu_in_guest_code() {
        let short = Duration::from_millis(20);
        let sync = TlbSync::default();
        let (a, b) = (sync.register(), sync.register());
        let gone = sync.register();
        let start = sync.enter(&gone);
        TlbSync::clean(&gone, start);
        drop(gone);
        assert!(sync.wait(sync.shoot_down(), short), "nobody in guest code, the gone vCPU uncounted");
        let old = sync.enter(&a);
        TlbSync::clean(&a, old);
        let epoch = sync.shoot_down();
        assert!(!sync.wait(epoch, short), "a runs with a TLB older than the shootdown");
        TlbSync::leave(&a);
        assert!(sync.wait(epoch, short), "a left guest code");
        assert_eq!(sync.enter(&b), epoch, "b enters after it: it sees the new epoch");
        TlbSync::clean(&b, epoch);
        assert!(sync.wait(epoch, short), "b is clean for it");
        let epoch = sync.shoot_down();
        let waiter = std::thread::scope(|s| {
            let w = s.spawn(|| sync.wait(epoch, SHOOTDOWN_TIMEOUT));
            std::thread::sleep(short);
            TlbSync::clean(&b, sync.current());
            w.join().unwrap()
        });
        assert!(waiter, "the waiter goes on once b flushed");
    }

    /// A shootdown a vCPU does not answer in time says so (security review
    /// 2026-12-08), so that the shared arena keeps the blocks it would have
    /// let go (`unmap_arena_blocks`).
    #[test]
    fn a_shootdown_that_times_out_says_so() {
        let loader = super::super::Loader::new_mock();
        assert!(loader.shared.shoot_down_tlbs(), "no vCPU in guest code");
        let stuck = loader.shared.tlb.register();
        let old = loader.shared.tlb.enter(&stuck);
        TlbSync::clean(&stuck, old);
        assert!(!loader.shared.shoot_down_tlbs(), "a vCPU still in guest code with its old TLB");
        TlbSync::leave(&stuck);
        assert!(loader.shared.shoot_down_tlbs());
    }

    /// ADR-0247: an object of the program's or of a DLL can be changed as
    /// its own memory is, but for the stack in it; free memory cannot, and
    /// what is past a program's memory is told by an error.
    #[test]
    fn a_programs_objects_are_memory_to_change() {
        let l = crate::loader::Loader::new_mock();
        l.shared.process_tables_ready.store(true, Ordering::Release);
        let block = l.shared.mem_mgr.lock_or_recover().alloc_kept(2 * PAGE_SIZE).unwrap();
        l.shared.mem_mgr.lock_or_recover().let_program_change(block);
        l.protect_objects(&[(block, 2 * PAGE_SIZE, 0x0001 | LX_OBJECT_EXEC)]);
        let code = PAG_COMMIT | PAG_READ | PAG_EXECUTE;
        assert_eq!(l.query_mem_low(block, 9 * PAGE_SIZE), (2 * PAGE_SIZE, code | PAG_BASE));
        assert_eq!(l.dos_set_mem(block + PAGE_SIZE, 4, PAG_READ | PAG_WRITE | PAG_EXECUTE), NO_ERROR);
        assert_eq!(l.query_mem_low(block, 9 * PAGE_SIZE), (PAGE_SIZE, code | PAG_BASE));
        assert_eq!(l.query_mem_low(block + PAGE_SIZE, 9 * PAGE_SIZE), (PAGE_SIZE, code | PAG_WRITE));
        assert_eq!(l.dos_set_mem(block + PAGE_SIZE, 2 * PAGE_SIZE, PAG_READ), ERROR_CROSSES_OBJECT_BOUNDARY);
        l.free_module_objects([block]);
        assert!(!l.shared.vmem.lock_or_recover().contains(block), "forgotten with its module");
        // The program's own objects, one with the stack in it.
        const OBJECT: u32 = 0x0002_0000;
        l.shared.dll_mgr.lock_or_recover().exe_objects = vec![(OBJECT, 8 * PAGE_SIZE - 5)];
        l.protect_objects(&[(OBJECT, 8 * PAGE_SIZE, LX_OBJECT_EXEC | LX_OBJECT_WRITE)]);
        let stack = OBJECT + 2 * PAGE_SIZE;
        l.sparse_thread_stack(stack, 4 * PAGE_SIZE);
        assert_eq!(l.dos_set_mem(OBJECT, PAGE_SIZE, PAG_READ), NO_ERROR);
        assert_eq!(l.dos_set_mem(OBJECT, 3 * PAGE_SIZE, PAG_READ), ERROR_CROSSES_OBJECT_BOUNDARY, "into the stack");
        assert_eq!(l.dos_set_mem(OBJECT + 7 * PAGE_SIZE, 8, PAG_READ), NO_ERROR, "behind the stack");
        assert_eq!(l.query_mem_low(OBJECT + 6 * PAGE_SIZE, PAGE_SIZE).1 & (PAG_COMMIT | PAG_WRITE), PAG_COMMIT | PAG_WRITE);
        assert_eq!(l.dos_set_mem(OBJECT + 8 * PAGE_SIZE, PAGE_SIZE, PAG_READ), ERROR_INVALID_ADDRESS, "free memory");
        l.guest_write::<u32>(0x9000, PAGE_SIZE).unwrap();
        assert_eq!(l.dos_query_mem(GUEST_MEM_SIZE, 0x9000, 0x9004), ERROR_INVALID_ADDRESS);
        assert_eq!(l.dos_query_mem(OBJECT, 0x9000, u32::MAX), ERROR_INVALID_PARAMETER);
        assert_eq!(l.guest_read::<u32>(0x9000), Some(PAGE_SIZE), "nothing written");
    }

    /// A call reads only what the program has: not what lies behind memory
    /// it reserved and did not commit, at any length, nor past its end.
    #[test]
    fn a_read_ends_where_the_programs_memory_does() {
        const SECRET: [u8; 8] = *b"secret\0\0";
        let l = crate::loader::Loader::new_mock();
        l.shared.process_tables_ready.store(true, Ordering::Release);
        let base = l.shared.mem_mgr.lock_or_recover().alloc_kept(PAGE_SIZE).unwrap();
        l.sync_allocations();
        assert_eq!(l.dos_alloc_mem(base, 3 * PAGE_SIZE, PAG_READ | PAG_WRITE), NO_ERROR);
        let at = l.guest_read::<u32>(base).unwrap();
        assert_eq!(l.dos_set_mem(at, PAGE_SIZE, PAG_COMMIT | PAG_READ), NO_ERROR);
        let behind = at + PAGE_SIZE;
        l.shared.guest_mem.write_bytes(behind - 4, b"abcd").unwrap();
        l.shared.guest_mem.write_bytes(behind, &SECRET).unwrap();

        assert_eq!(l.guest_read::<u32>(behind - 4), Some(u32::from_le_bytes(*b"abcd")), "read-only is readable");
        assert_eq!((l.guest_read::<u8>(behind), l.guest_read::<u32>(behind), l.guest_read::<u32>(behind - 2)), (None, None, None));
        for len in [1, 8, 0x1001, 0x1_0001] { assert_eq!(l.guest_read_bytes(behind, len), None, "{len} bytes"); }
        assert_eq!(l.guest_read_bytes(behind - 4, 5), None, "into it");
        assert_eq!(l.guest_read_bytes(behind - 4, 4).as_deref(), Some(&b"abcd"[..]));
        assert_eq!(l.guest_read_bytes(behind, 0), Some(Vec::new()), "nothing to read");
        assert_eq!(l.read_guest_string(behind), "");
        assert_eq!(l.read_guest_string(behind - 4), "abcd", "ends with the program's memory");
        assert_eq!(l.dos_set_mem(behind, PAGE_SIZE, PAG_COMMIT | PAG_READ | PAG_WRITE), NO_ERROR);
        assert!(l.guest_read::<u32>(behind).is_some(), "its own now");
    }

    /// Thread 1's stack is the `STACKSIZE` bytes below the entry ESP, in
    /// its object; whole pages above a page shared with data are sparse.
    #[test]
    fn the_main_stack_lies_below_the_entry_esp() {
        // Open Watcom: data and the stack in one object, ESP at its end.
        let watcom = MainStack::of(0x20000, 0x101F0, 0x301F0, 0x10000).expect("a stack");
        assert_eq!(watcom, MainStack { bottom: 0x201F0, top: 0x301F0, commit: 0 });
        assert_eq!(watcom.sparse_pages(), (0x21000, 0x10000), "the page shared with data stays committed");
        // lx-link: a stack object of its own.
        let own = MainStack::of(0x30000, 0x10000, 0x40000, 0x10000).expect("a stack");
        assert_eq!(own.sparse_pages(), (0x30000, 0x10000));
        assert_eq!(MainStack::of(0x30000, 0x8000, 0x38000, 0x10000).map(|s| s.bottom), Some(0x30000), "not below its object");
        assert_eq!(MainStack::of(0x30000, 0x10000, 0x40000, 0), None, "no STACKSIZE");
        assert_eq!(MainStack::of(0x30000, 0x10000, 0x40004, 0x1000), None, "ESP past the object");
        assert_eq!(MainStack::of(0x30000, 0x10000, 0x30000, 0x1000), None, "ESP at the object's base");
        let tiny = MainStack::of(0x30000, 0x10000, 0x30800, 0x100).expect("a stack");
        assert_eq!(tiny.sparse_pages(), (0x31000, 0), "no whole page: nothing sparse");
    }

    /// Executable objects are known by page until their module is freed.
    #[test]
    fn executable_objects_are_known_by_page() {
        let mut map = PageMap::default();
        map.mark_executable(0x10000, 0x1801);
        assert!(map.executable(0x10000) && map.executable(0x11000));
        assert!(!map.executable(0x12000), "past the object");
        assert!(!map.executable(0xF000), "before it");
        map.mark_executable(0x20000, 0);
        assert!(!map.executable(0x20000), "an empty object");
        map.forget_executable(0x10000);
        assert!(!map.executable(0x10000));
    }

    #[test]
    fn a_committed_writable_allocation_is_present_and_writable() {
        let mut map = PageMap::default();
        assert_eq!(map.allocate(BASE, 3 * PAGE_SIZE, RW).len(), 3, "every page's entry, present and writable");
        assert!(map.contains(BASE + 2 * PAGE_SIZE + 5));
        assert!(!map.contains(BASE + 3 * PAGE_SIZE));
        assert_eq!(map.query(BASE, 0x10000), Some((3 * PAGE_SIZE, RW | PAG_BASE)));
        assert_eq!(map.query(BASE + PAGE_SIZE, 1), Some((PAGE_SIZE, RW)), "not the base; one page asked for");
    }

    #[test]
    fn reserved_read_only_and_guard_pages_get_their_entries() {
        let mut map = PageMap::default();
        let reserved = map.allocate(BASE, 2 * PAGE_SIZE, PAG_READ | PAG_WRITE);
        assert_eq!(reserved, vec![(BASE, PageAccess::None), (BASE + PAGE_SIZE, PageAccess::None)]);
        assert_eq!(map.query(BASE, PAGE_SIZE * 2), Some((2 * PAGE_SIZE, PAG_READ | PAG_WRITE | PAG_BASE)), "uncommitted: the allocation's access");
        let read = map.allocate(BASE + 0x10000, PAGE_SIZE, PAG_COMMIT | PAG_READ);
        assert_eq!(read, vec![(BASE + 0x10000, PageAccess::Read)]);
        let guard = map.allocate(BASE + 0x20000, PAGE_SIZE, RW | PAG_GUARD);
        assert_eq!(guard, vec![(BASE + 0x20000, PageAccess::None)]);
        assert!(map.free(BASE).unwrap().is_empty(), "reserved pages: not present already");
        assert_eq!(map.free(BASE + 0x10000).unwrap(), vec![(BASE + 0x10000, PageAccess::None)], "freed: not present");
        assert_eq!(map.free(BASE), None);
        assert!(!map.contains(BASE));
    }

    #[test]
    fn set_mem_commits_decommits_and_changes_access() {
        let mut map = PageMap::default();
        map.allocate(BASE, 4 * PAGE_SIZE, PAG_READ | PAG_WRITE);
        let o = map.set(BASE + PAGE_SIZE, 2 * PAGE_SIZE, PAG_COMMIT | PAG_DEFAULT).unwrap().unwrap();
        assert_eq!(o.committed, vec![BASE + PAGE_SIZE, BASE + 2 * PAGE_SIZE]);
        assert_eq!(o.changes, vec![(BASE + PAGE_SIZE, PageAccess::ReadWrite), (BASE + 2 * PAGE_SIZE, PageAccess::ReadWrite)]);
        assert!(!o.downgrade);
        assert_eq!(map.query(BASE, 0x10000), Some((PAGE_SIZE, PAG_READ | PAG_WRITE | PAG_BASE)), "page 0 still reserved");
        assert_eq!(map.query(BASE + PAGE_SIZE, 0x10000), Some((2 * PAGE_SIZE, RW)));
        let o = map.set(BASE + PAGE_SIZE, 1, PAG_READ).unwrap().unwrap();
        assert_eq!((o.changes, o.downgrade), (vec![(BASE + PAGE_SIZE, PageAccess::Read)], true), "read-only: a downgrade");
        let o = map.set(BASE + 2 * PAGE_SIZE, PAGE_SIZE, PAG_DECOMMIT).unwrap().unwrap();
        assert_eq!((o.changes, o.downgrade), (vec![(BASE + 2 * PAGE_SIZE, PageAccess::None)], true));
        assert_eq!(map.query(BASE + 2 * PAGE_SIZE, PAGE_SIZE), Some((PAGE_SIZE, PAG_READ | PAG_WRITE)));
    }

    #[test]
    fn set_mem_refuses_what_os2_refuses() {
        let mut map = PageMap::default();
        map.allocate(BASE, 2 * PAGE_SIZE, RW);
        assert_eq!(map.set(BASE + 3 * PAGE_SIZE, 1, RW), None, "outside every allocation");
        assert_eq!(map.set(BASE, PAGE_SIZE, PAG_COMMIT | PAG_READ), Some(Err(ERROR_ACCESS_DENIED)), "committed already");
        assert_eq!(map.set(BASE, 3 * PAGE_SIZE, PAG_READ), Some(Err(ERROR_CROSSES_OBJECT_BOUNDARY)), "past the allocation");
        assert_eq!(map.set(BASE, 0, PAG_READ), Some(Err(ERROR_INVALID_PARAMETER)), "no bytes");
        assert_eq!(map.set(BASE, 1, PAG_COMMIT | PAG_DECOMMIT), Some(Err(ERROR_INVALID_PARAMETER)));
        assert_eq!(map.set(BASE, 1, PAG_DECOMMIT | PAG_READ), Some(Err(ERROR_INVALID_PARAMETER)));
        assert_eq!(map.set(BASE, 1, 0), Some(Err(ERROR_INVALID_PARAMETER)), "no access");
        assert_eq!(map.set(BASE, 1, 0x8000_0000), Some(Err(ERROR_INVALID_PARAMETER)), "an unknown flag");
        map.set(BASE, PAGE_SIZE, PAG_DECOMMIT).unwrap().unwrap();
        assert_eq!(map.set(BASE, PAGE_SIZE, PAG_DECOMMIT), Some(Err(ERROR_ACCESS_DENIED)), "not committed");
        assert_eq!(map.set(BASE, PAGE_SIZE, PAG_READ), Some(Err(ERROR_ACCESS_DENIED)), "access of an uncommitted page");
    }

    /// Pages of objects without the write flag are read-only, but for one a
    /// writable object shares; byte sizes round up to whole pages.
    #[test]
    fn read_only_objects_lose_only_their_own_pages() {
        const CODE: u32 = 0x0001 | 0x0004;
        const DATA: u32 = 0x0001 | LX_OBJECT_WRITE;
        assert_eq!(read_only_pages(&[(0x10000, 0x2100, CODE), (0x20000, 0x1000, DATA)]),
                   vec![0x10000, 0x11000, 0x12000], "a partial last page counts");
        assert_eq!(read_only_pages(&[(0x10000, 0x1800, CODE), (0x11000, 0x1000, DATA)]),
                   vec![0x10000], "the page shared with data stays writable");
        assert!(read_only_pages(&[(0x10000, 0x1000, DATA)]).is_empty());
        assert!(read_only_pages(&[(0x10000, 0, CODE)]).is_empty(), "no bytes");
        assert_eq!(read_only_pages(&[(u32::MAX - 0xFFF, 0x2000, CODE)]), vec![u32::MAX - 0xFFF], "no overflow");
    }

    /// DosQueryMem on memory DosAllocMem did not allocate answers from the
    /// process tables: an allocator block committed and writable, its first
    /// page the base, the run ending at the next block; free pages
    /// PAG_FREE; a read-only page read-only; a code object's page
    /// PAG_EXECUTE until its module is freed.
    /// An executable object's whole tiles become 16-bit code descriptors
    /// (a far return to a `DosFlatToSel` code address works, as LIBCn's
    /// Far16 thunk needs); a tile a data object shares stays data; the
    /// start-up's LDT fill keeps them; freeing the object makes them data.
    #[test]
    fn executable_objects_get_code_tiles() {
        let l = super::super::Loader::new_mock();
        let is_code = |addr: u32| l.descriptor(ldt_selector(addr)) >> 40 & 0x18 == 0x18;
        let base = l.shared.mem_mgr.lock_or_recover().alloc_tile_aligned(3 * TILE_SIZE).unwrap();
        let objects = [(base, 2 * TILE_SIZE + 0x100, LX_OBJECT_EXEC | 0x2001), (base + 2 * TILE_SIZE + 0x1000, 0x1000, 0x2003)];
        l.set_code_tiles(&objects);
        assert!(is_code(base) && is_code(base + TILE_SIZE), "the code's own tiles");
        assert!(!is_code(base + 2 * TILE_SIZE), "a tile the data object shares");
        // The fill at start-up (setup_idt) keeps what the loader wrote.
        l.system_write::<u64>(LDT_BASE + (base / TILE_SIZE + 2) * 8, 0).unwrap();
        l.setup_idt();
        assert!(is_code(base) && is_code(base + TILE_SIZE) && !is_code(base + 2 * TILE_SIZE));
        l.free_module_objects([base]);
        assert!(!is_code(base) && !is_code(base + TILE_SIZE), "data tiles again");
    }

    /// DosQueryMemState (the Toolkit's addendum): committed pages present and
    /// swappable, reserved ones not present, the size the run sharing the
    /// first page's state; beyond guest memory ERROR_INVALID_ADDRESS.
    #[test]
    fn query_mem_state_reports_the_first_pages_run() {
        let l = super::super::Loader::new_mock();
        l.ensure_process_tables();
        let (ppb, psize, pstate) = (0x3000, 0x3004, 0x3008);
        let state = |pb: u32, cb: u32| {
            l.guest_write::<u32>(psize, cb).unwrap();
            assert_eq!(l.dos_query_mem_state(pb, psize, pstate), NO_ERROR);
            (l.guest_read::<u32>(psize).unwrap(), l.guest_read::<u32>(pstate).unwrap())
        };
        assert_eq!(l.dos_alloc_mem(ppb, 4 * PAGE_SIZE, PAG_READ | PAG_WRITE), NO_ERROR, "reserved");
        let pb = l.guest_read::<u32>(ppb).unwrap();
        assert_eq!(l.dos_set_mem(pb, 2 * PAGE_SIZE, PAG_COMMIT | PAG_DEFAULT), NO_ERROR, "two pages committed");
        assert_eq!(state(pb + 10, 4 * PAGE_SIZE), (2 * PAGE_SIZE, 0x21), "present and swappable, the committed run");
        assert_eq!(state(pb + 2 * PAGE_SIZE, 2 * PAGE_SIZE).1, 0, "reserved: not present");
        l.guest_write::<u32>(psize, PAGE_SIZE).unwrap();
        assert_eq!(l.dos_query_mem_state(GUEST_MEM_SIZE, psize, pstate), ERROR_INVALID_ADDRESS);
        l.guest_write::<u32>(psize, 0).unwrap();
        assert_eq!(l.dos_query_mem_state(pb, psize, pstate), ERROR_INVALID_PARAMETER, "a zero size");
    }

    #[test]
    fn query_mem_answers_untracked_memory_from_the_page_tables() {
        let l = super::super::Loader::new_mock();
        l.ensure_process_tables();
        let (pcb, pflag) = (0x3000, 0x3004);
        let query = |pb: u32, cb: u32| {
            l.guest_write::<u32>(pcb, cb).unwrap();
            assert_eq!(l.dos_query_mem(pb, pcb, pflag), NO_ERROR);
            (l.guest_read::<u32>(pcb).unwrap(), l.guest_read::<u32>(pflag).unwrap())
        };
        let a = l.shared.mem_mgr.lock().unwrap().alloc(2 * PAGE_SIZE).unwrap();
        let b = l.shared.mem_mgr.lock().unwrap().alloc(PAGE_SIZE).unwrap();
        assert_eq!(b, a + 2 * PAGE_SIZE, "the next block right after");
        assert_eq!(query(a, 0x10000), (2 * PAGE_SIZE, RW | PAG_BASE), "the run ends where the next block starts");
        assert_eq!(query(a + PAGE_SIZE, 0x10000), (PAGE_SIZE, RW), "not the base");
        assert_eq!(query(b + PAGE_SIZE, 2 * PAGE_SIZE), (2 * PAGE_SIZE, PAG_FREE), "free pages");
        l.protect_objects(&[(a, PAGE_SIZE, LX_OBJECT_EXEC | 0x0001)]);
        assert_eq!(query(a, 0x10000), (PAGE_SIZE, PAG_COMMIT | PAG_READ | PAG_EXECUTE | PAG_BASE), "a code object page");
        l.protect_objects(&[(a + PAGE_SIZE, PAGE_SIZE, 0x0001)]);
        assert_eq!(query(a + PAGE_SIZE, PAGE_SIZE), (PAGE_SIZE, PAG_COMMIT | PAG_READ), "a read-only data page: no PAG_EXECUTE");
        l.free_module_objects([a]);
        assert_eq!(query(a, PAGE_SIZE), (PAGE_SIZE, PAG_FREE), "freed: no PAG_EXECUTE left");
        // Without a session the arena holds no block (ADR-0049 addendum).
        assert_eq!(query(SHARED_ARENA_BASE, PAGE_SIZE), (PAGE_SIZE, PAG_FREE));
        // Warpine's supervisor-only areas: reserved without access, not
        // committed and writable (security review 2026-12-08), the run
        // ending where they end.
        use super::super::paging::{PAGING_ARENA_BASE, PROCESS_TABLES};
        for area in [PAGING_HIGH_BASE, PDPT_AREA_BASE, PROCESS_TABLES, PAGING_ARENA_BASE] {
            assert_eq!(query(area, 2 * PAGE_SIZE), (2 * PAGE_SIZE, RESERVED_NO_ACCESS), "{area:#x}");
        }
        assert_eq!(query(SHARED_ARENA_BASE - PAGE_SIZE, 2 * PAGE_SIZE), (PAGE_SIZE, RESERVED_NO_ACCESS),
                   "the PDPT area ends at the shared arena");
    }

    /// Code review 2026-12-03: host writes for the guest respect its page
    /// protection (a read-only object refuses them, an output pointer
    /// there is no place for a handle), and DosQueryMem's size at an
    /// untracked page does not overflow.
    #[test]
    fn host_writes_respect_read_only_pages_and_query_mem_does_not_overflow() {
        let l = super::super::Loader::new_mock();
        l.ensure_process_tables();
        let a = l.shared.mem_mgr.lock().unwrap().alloc(2 * PAGE_SIZE).unwrap();
        assert!(l.guest_write::<u32>(a, 1).is_some() && l.guest_output_ok(a, 4));
        l.protect_objects(&[(a, PAGE_SIZE, 0x0001)]);
        assert_eq!(l.guest_write::<u32>(a, 2), None, "a read-only page");
        assert_eq!(l.guest_write_bytes(a + PAGE_SIZE - 2, &[1, 2, 3, 4]), None, "one byte of it is enough");
        assert!(!l.guest_output_ok(a, 4));
        assert!(l.guest_write::<u32>(a.wrapping_add(PAGE_SIZE), 3).is_some(), "the next page is writable");
        assert!(!l.guest_output_ok(GDT_BASE, 4), "Warpine's protected memory");
        let (pcb, pflag) = (0x3000, 0x3004);
        l.guest_write::<u32>(pcb, u32::MAX).unwrap();
        assert_eq!(l.dos_query_mem(MAGIC_API_BASE as u32, pcb, pflag), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(pcb), Some(PAGE_SIZE), "no overflow from a huge size");
    }

    /// ADR-0244: a call writes for the program only where it has memory: a
    /// read of 64 MB into a buffer of 32 bytes went through the reserved
    /// page behind it and on over a thread's stack.
    #[test]
    fn a_call_does_not_write_past_the_programs_memory() {
        let l = super::super::Loader::new_mock();
        l.ensure_process_tables();
        let (pp, two) = (0x3000, 2 * PAGE_SIZE);
        assert_eq!(l.dos_alloc_mem(pp, two, PAG_READ | PAG_WRITE), NO_ERROR);
        let block = l.guest_read::<u32>(pp).unwrap();
        assert_eq!(l.dos_set_mem(block, PAGE_SIZE, RW), NO_ERROR);
        let stack = l.shared.mem_mgr.lock().unwrap().alloc(0x10000).unwrap();
        l.sparse_thread_stack(stack, 0x10000);
        assert!(l.guest_output_ok(block + PAGE_SIZE - 32, 32));
        assert!(!l.guest_output_ok(block + PAGE_SIZE - 32, 33), "the next page is only reserved");
        assert!(l.guest_slice_mut(block, (stack + 0x10000 - block) as usize).is_none());
        assert!(l.guest_write_bytes(block + PAGE_SIZE, &[1]).is_none());
        // Nor does it read far past it (DosWrite with a wrong length).
        assert_eq!(l.dos_write(1, block, 0x100_0000, 0), ERROR_INVALID_PARAMETER);
        assert!(l.guest_read_buffer(block, 0x1_0001).is_none());
        let long = l.alloc_zeroed(0x2_0000).unwrap();
        assert_eq!(l.guest_read_buffer(long, 0x2_0000).map(|b| b.len()), Some(0x2_0000));
        assert_eq!(l.dos_set_mem(block + PAGE_SIZE, PAGE_SIZE, RW | PAG_GUARD), NO_ERROR);
        assert!(l.guest_output_ok(block, two as usize), "a guard page is the program's");
        assert!(l.guest_output_ok(stack + 0x8000, 0x8000), "a stack grows");
        // Allocated just now, and not in the tables yet; then free.
        let new = l.shared.mem_mgr.lock().unwrap().alloc(PAGE_SIZE).unwrap();
        assert!(l.guest_output_ok(new, 4));
        l.shared.mem_mgr.lock().unwrap().free(new);
        l.sync_allocations();
        assert!(!l.guest_output_ok(new, 4), "free memory");
        // A WE program's OBJ_ANY memory, below 4 GB in Warpine's view.
        assert!(l.enable_we_pool());
        let block = l.pool_alloc_zeroed(PAGE_SIZE).unwrap();
        assert!(l.guest_output_ok(block, PAGE_SIZE as usize));
        assert!(!l.guest_output_ok(block, PAGE_SIZE as usize + 1), "nothing behind it");
    }

    /// A sparse stack: its top page committed, a guard below, the rest
    /// reserved; a touch anywhere below commits up to the committed part
    /// and moves the guard; the bottom pages raise the exhaustion once.
    /// A thread's end gives back its sparse stack while another thread
    /// allocates (CI once: a new thread's stack at the ended one's address
    /// lost its pages, as the old region's page states were written "not
    /// present" after the memory was already handed out). Page states go
    /// first now (`release_thread_memory`, `DosFreeMem`), so a block the
    /// other thread is given keeps its pages present.
    #[test]
    fn a_freed_stack_never_unmaps_a_block_given_out_meanwhile() {
        use super::super::Loader;
        const STACK: u32 = 8 * PAGE_SIZE;
        let l = Loader::new_mock();
        l.ensure_process_tables();
        let present = |page: u32| process_pte_at(page).and_then(|at| l.system_read::<u64>(at)).is_some_and(|e| e & 1 != 0);
        let lost = std::sync::atomic::AtomicU32::new(0);
        std::thread::scope(|s| {
            s.spawn(|| for _ in 0..30000 {
                let Some(stack) = l.shared.mem_mgr.lock().unwrap().alloc(STACK) else { continue };
                let tib = l.shared.mem_mgr.lock().unwrap().alloc(PAGE_SIZE).unwrap();
                l.sparse_thread_stack(stack, STACK);
                l.release_thread_memory(stack, tib, 0);
            });
            s.spawn(|| for _ in 0..30000 {
                let Some(b) = l.shared.mem_mgr.lock().unwrap().alloc(STACK) else { continue };
                l.sync_allocations();
                // The top page: the one a sparse stack commits, and so the one
                // a late write of its states would unmap.
                for _ in 0..20 {
                    if !present(b + STACK - PAGE_SIZE) { lost.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
                    std::hint::spin_loop();
                }
                l.shared.mem_mgr.lock().unwrap().free(b);
            });
        });
        assert_eq!(lost.load(std::sync::atomic::Ordering::Relaxed), 0, "a block given out lost its pages");
    }

    /// The same for `DosFreeMem`: a committed block's page states go
    /// before the block does, so a block given out meanwhile at its
    /// address keeps its pages.
    #[test]
    fn dos_free_mem_never_unmaps_a_block_given_out_meanwhile() {
        use super::super::Loader;
        const SIZE: u32 = 8 * PAGE_SIZE;
        let l = Loader::new_mock();
        l.ensure_process_tables();
        let present = |page: u32| process_pte_at(page).and_then(|at| l.system_read::<u64>(at)).is_some_and(|e| e & 1 != 0);
        let lost = std::sync::atomic::AtomicU32::new(0);
        let ppb = 0x0010_0000;
        std::thread::scope(|s| {
            s.spawn(|| for _ in 0..30000 {
                if l.dos_alloc_mem(ppb, SIZE, PAG_COMMIT | PAG_READ | PAG_WRITE) != 0 { continue; }
                let a = l.guest_read::<u32>(ppb).unwrap();
                assert_eq!(l.dos_free_mem(a), 0);
            });
            s.spawn(|| for _ in 0..30000 {
                let Some(b) = l.shared.mem_mgr.lock().unwrap().alloc(SIZE) else { continue };
                l.sync_allocations();
                for _ in 0..20 {
                    if !present(b) { lost.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
                    std::hint::spin_loop();
                }
                l.shared.mem_mgr.lock().unwrap().free(b);
            });
        });
        assert_eq!(lost.load(std::sync::atomic::Ordering::Relaxed), 0, "a block given out lost its pages");
    }

    /// A stack with more than its top page committed at the start (a WE
    /// program's `stack_commit`, ADR-0180 addendum part 14): those pages
    /// present, the guard below them, the rest reserved; a commit as large
    /// as the stack still leaves a guard page and one below it.
    #[test]
    fn a_stack_can_start_with_more_committed() {
        let mut map = PageMap::default();
        let changes = map.allocate_stack_committing(BASE, 8 * PAGE_SIZE, 3);
        assert!(changes[5..].iter().all(|c| c.1 == PageAccess::ReadWrite) && changes[..5].iter().all(|c| c.1 == PageAccess::None));
        let rw = PAG_READ | PAG_WRITE;
        assert_eq!(map.query(BASE + 5 * PAGE_SIZE, 3 * PAGE_SIZE), Some((3 * PAGE_SIZE, rw | PAG_COMMIT)));
        assert_eq!(map.query(BASE + 4 * PAGE_SIZE, PAGE_SIZE), Some((PAGE_SIZE, rw | PAG_COMMIT | PAG_GUARD)));
        let mut map = PageMap::default();
        let changes = map.allocate_stack_committing(BASE, 8 * PAGE_SIZE, 100);
        assert_eq!(changes.iter().filter(|c| c.1 == PageAccess::ReadWrite).count(), 6, "two pages stay reserved");
        assert_eq!(map.query(BASE + PAGE_SIZE, PAGE_SIZE), Some((PAGE_SIZE, rw | PAG_COMMIT | PAG_GUARD)));
        assert_eq!(MainStack::of(0x30000, 0x10000, 0x40000, 0x10000).map(|s| s.committing(0x4000).commit), Some(0x4000));
    }

    #[test]
    fn a_sparse_stack_grows_down_and_runs_out_once() {
        let mut map = PageMap::default();
        assert!(map.allocate_stack(BASE, 3 * PAGE_SIZE).is_empty(), "too small: committed whole");
        assert!(!map.contains(BASE));
        let changes = map.allocate_stack(BASE, 8 * PAGE_SIZE);
        assert_eq!(changes.len(), 8);
        assert_eq!(changes[7], (BASE + 7 * PAGE_SIZE, PageAccess::ReadWrite), "the top page present");
        assert!(changes[..7].iter().all(|c| c.1 == PageAccess::None), "the rest not present");
        let rw = PAG_READ | PAG_WRITE;
        assert_eq!(map.query(BASE + 7 * PAGE_SIZE, PAGE_SIZE), Some((PAGE_SIZE, rw | PAG_COMMIT)));
        assert_eq!(map.query(BASE + 6 * PAGE_SIZE, PAGE_SIZE), Some((PAGE_SIZE, rw | PAG_COMMIT | PAG_GUARD)));
        assert_eq!(map.query(BASE, 6 * PAGE_SIZE), Some((6 * PAGE_SIZE, rw | PAG_BASE)), "reserved");
        // A frame larger than a page: a touch two pages below the guard.
        let (kind, changes) = map.fault(BASE + 4 * PAGE_SIZE + 16, true, false).unwrap();
        assert_eq!(kind, FaultKind::Retry);
        assert_eq!(changes.iter().map(|c| c.0).collect::<Vec<_>>(),
                   vec![BASE + 4 * PAGE_SIZE, BASE + 5 * PAGE_SIZE, BASE + 6 * PAGE_SIZE]);
        assert_eq!(map.query(BASE + 3 * PAGE_SIZE, PAGE_SIZE), Some((PAGE_SIZE, rw | PAG_COMMIT | PAG_GUARD)), "the new guard");
        assert_eq!(map.query(BASE + 4 * PAGE_SIZE, 0x10000), Some((4 * PAGE_SIZE, rw | PAG_COMMIT)));
        assert_eq!(map.fault(BASE + 2 * PAGE_SIZE, false, false).unwrap().0, FaultKind::Retry);
        assert_eq!(map.fault(BASE + PAGE_SIZE, false, false).unwrap().0, FaultKind::StackExhausted, "the bottom pages");
        assert_eq!(map.fault(BASE, false, false).unwrap().0, FaultKind::Retry, "once");
        assert_eq!(map.query(BASE, 0x10000), Some((8 * PAGE_SIZE, rw | PAG_COMMIT | PAG_BASE)), "all committed now");
        assert_eq!(map.free(BASE).unwrap().len(), 8, "every page not present again");
    }

    #[test]
    fn faults_retry_take_a_guard_or_violate() {
        let mut map = PageMap::default();
        map.allocate(BASE, 3 * PAGE_SIZE, PAG_READ | PAG_WRITE);
        map.set(BASE, PAGE_SIZE, PAG_COMMIT | PAG_READ).unwrap().unwrap();
        map.set(BASE + PAGE_SIZE, PAGE_SIZE, RW | PAG_GUARD).unwrap().unwrap();
        assert_eq!(map.fault(BASE + 8, false, false), Some((FaultKind::Retry, vec![(BASE, PageAccess::Read)])), "reading a readable page: a stale TLB");
        assert_eq!(map.fault(BASE + 8, true, false), Some((FaultKind::Violation, vec![])), "writing a read-only page");
        assert_eq!(map.fault(BASE + PAGE_SIZE, true, false), Some((FaultKind::Guard, vec![(BASE + PAGE_SIZE, PageAccess::ReadWrite)])));
        assert_eq!(map.fault(BASE + PAGE_SIZE, true, false), Some((FaultKind::Retry, vec![(BASE + PAGE_SIZE, PageAccess::ReadWrite)])), "the guard is gone");
        assert_eq!(map.fault(BASE + 2 * PAGE_SIZE, false, false), Some((FaultKind::Violation, vec![])), "reserved");
        assert_eq!(map.fault(BASE + 3 * PAGE_SIZE, false, false), None, "untracked");
    }

    /// Instruction fetches (ADR-0131): a committed page without
    /// PAG_EXECUTE is a violation, never a stale entry, a guard or a
    /// stack to grow; with PAG_EXECUTE the fetch runs again.
    #[test]
    fn fetches_need_pag_execute() {
        let mut map = PageMap::default();
        map.allocate(BASE, 2 * PAGE_SIZE, PAG_READ | PAG_WRITE);
        map.set(BASE, 2 * PAGE_SIZE, RW).unwrap().unwrap();
        assert_eq!(map.fault(BASE + 8, false, true), Some((FaultKind::Violation, vec![])), "read-write, no PAG_EXECUTE");
        let out = map.set(BASE + PAGE_SIZE, PAGE_SIZE, PAG_READ | PAG_EXECUTE).unwrap().unwrap();
        assert_eq!(out.changes, vec![(BASE + PAGE_SIZE, PageAccess::ReadExec)]);
        assert!(out.downgrade, "losing write");
        assert_eq!(map.fault(BASE + PAGE_SIZE, false, true), Some((FaultKind::Retry, vec![(BASE + PAGE_SIZE, PageAccess::ReadExec)])));
        let out = map.set(BASE + PAGE_SIZE, PAGE_SIZE, PAG_READ).unwrap().unwrap();
        assert!(out.downgrade, "losing execute flushes the TLBs");
        // A sparse stack's committed top page: a fetch does not grow it.
        let stack = BASE + 0x10_0000;
        map.allocate_stack(stack, 8 * PAGE_SIZE);
        assert_eq!(map.fault(stack + 7 * PAGE_SIZE, false, true), Some((FaultKind::Violation, vec![])));
    }

    /// Page states at 64 bits (ADR-0210): a block past 4 GB, larger than
    /// it, reserved, committed, guarded, queried and freed as at 32.
    #[test]
    fn page_states_work_at_64_bits() {
        const GB: u64 = 1 << 30;
        let base = 512 * GB;
        let mut map = PageMap::<u64>::default();
        let changes = map.allocate(base, 5 * GB, PAG_READ | PAG_WRITE);
        assert_eq!(changes.len() as u64, 5 * GB / 4096);
        assert_eq!(changes.last().copied(), Some((base + 5 * GB - 4096, PageAccess::None)), "reserved");
        assert!(map.contains(base + 5 * GB - 1) && !map.contains(base + 5 * GB));
        let page = base + 4 * GB + 0x2000;
        let out = map.set(page, 0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE).unwrap().unwrap();
        assert_eq!(out.committed, vec![page, page + 0x1000]);
        assert_eq!(map.query(page, 0x10000), Some((0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE)));
        assert!(map.set(page + 0x1000, 0x1000, PAG_READ | PAG_WRITE | PAG_GUARD).unwrap().is_ok());
        assert_eq!(map.fault(page + 0x1000, true, false).map(|f| f.0), Some(FaultKind::Guard));
        assert_eq!(map.fault(page + 0x1000, true, false).map(|f| f.0), Some(FaultKind::Retry));
        assert_eq!(map.fault(base, false, false).map(|f| f.0), Some(FaultKind::Violation), "reserved");
        assert_eq!(map.set(base + 5 * GB - 0x1000, 0x2000, PAG_COMMIT | PAG_READ).unwrap(), Err(ERROR_CROSSES_OBJECT_BOUNDARY), "past its end");
        assert_eq!(map.query(base, 0x1000).map(|q| q.1 & PAG_BASE), Some(PAG_BASE));
        let freed = map.free(base).unwrap();
        assert_eq!(freed, vec![(page, PageAccess::None), (page + 0x1000, PageAccess::None)], "the committed pages go");
        assert!(!map.contains(page));
    }

    /// WrpAllocMem / WrpSetMem / WrpQueryMem of a 32-bit program
    /// (ADR-0210 addendum 2026-12-20): the Dos calls with their sizes
    /// `ULONGLONG`s; nothing of 4 GB or more.
    #[test]
    fn the_wide_memory_calls_of_a_32_bit_program() {
        let l = super::super::Loader::new_mock();
        l.ensure_process_tables();
        let (ppb, pcb, pflag) = (0x3000, 0x3008, 0x3010);
        let rw = PAG_READ | PAG_WRITE;
        l.guest_write::<u64>(pcb, 0x1801).unwrap();
        assert_eq!(l.wrp_alloc_mem(ppb, pcb, rw), NO_ERROR);
        let pb = l.guest_read::<u32>(ppb).unwrap();
        assert!(pb != 0 && l.guest_read::<u64>(pcb) == Some(0x2000), "the size given, in whole pages");
        l.guest_write::<u64>(pcb, 0x1000).unwrap();
        assert_eq!(l.wrp_set_mem(pb, pcb, PAG_COMMIT | PAG_DEFAULT), NO_ERROR);
        assert_eq!(l.guest_read::<u64>(pcb), Some(0x1000), "only read");
        l.guest_write::<u64>(pcb, u64::MAX).unwrap();
        assert_eq!(l.wrp_query_mem(pb, pcb, pflag), NO_ERROR);
        assert_eq!((l.guest_read::<u64>(pcb), l.guest_read::<u32>(pflag)), (Some(0x1000), Some(PAG_COMMIT | rw | PAG_BASE)));
        l.guest_write::<u64>(pcb, 0x10000).unwrap();
        assert_eq!(l.wrp_query_mem(pb + 0x1000, pcb, pflag), NO_ERROR);
        assert_eq!((l.guest_read::<u64>(pcb), l.guest_read::<u32>(pflag)), (Some(0x1000), Some(rw)), "the reserved page");
        // 4 GB and more: no room, and no block that long.
        l.guest_write::<u64>(pcb, 1 << 32).unwrap();
        assert_eq!(l.wrp_alloc_mem(ppb, pcb, rw), ERROR_NOT_ENOUGH_MEMORY);
        assert_eq!(l.guest_read::<u64>(pcb), Some(1 << 32), "the size left as it was");
        assert_eq!(l.wrp_set_mem(pb, pcb, PAG_READ), ERROR_CROSSES_OBJECT_BOUNDARY);
        // The area's flag is a WE program's; sizes of 0; places that are no memory.
        l.guest_write::<u64>(pcb, 0x1000).unwrap();
        assert_eq!(l.wrp_alloc_mem(ppb, pcb, rw | WRP_OBJ_AREA), ERROR_INVALID_PARAMETER);
        l.guest_write::<u64>(pcb, 0).unwrap();
        assert_eq!(l.wrp_alloc_mem(ppb, pcb, rw), ERROR_INVALID_PARAMETER);
        assert_eq!(l.wrp_set_mem(pb, pcb, PAG_READ), ERROR_INVALID_PARAMETER);
        assert_eq!(l.wrp_query_mem(pb, pcb, pflag), ERROR_INVALID_PARAMETER);
        assert_eq!(l.wrp_alloc_mem(ppb, 0, rw), ERROR_INVALID_PARAMETER);
        assert_eq!(l.wrp_set_mem(pb, 0, PAG_READ), ERROR_INVALID_PARAMETER);
        assert_eq!(l.wrp_query_mem(pb, 0, pflag), ERROR_INVALID_PARAMETER);
        l.guest_write::<u64>(pcb, 0x1000).unwrap();
        assert_eq!(l.wrp_query_mem(pb, pcb, 0), ERROR_INVALID_PARAMETER);
        assert_eq!(l.dos_free_mem(pb), NO_ERROR);
        // The places side by side, either first (round thirty-seven: the
        // address's was taken for 8 bytes); overlapping, refused.
        for (ppb, rc) in [(pcb - 4, NO_ERROR), (pcb + 8, NO_ERROR), (pcb - 3, ERROR_INVALID_PARAMETER), (pcb, ERROR_INVALID_PARAMETER),
                          (pcb + 4, ERROR_INVALID_PARAMETER)] {
            l.guest_write::<u64>(pcb, 0x1000).unwrap();
            assert_eq!(l.wrp_alloc_mem(ppb, pcb, rw), rc, "{ppb:#x}");
        }
    }
}
