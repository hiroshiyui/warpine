// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::sync::Arc;

thread_local! {
    /// Set when this host thread freed a block: its vCPU flushes its own
    /// TLB before it runs guest code again, so that the thread cannot use
    /// memory it freed (ADR-0114).
    static FREED_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether this host thread freed a block since the last call.
pub fn take_freed_here() -> bool {
    FREED_HERE.with(|f| f.replace(false))
}

pub use super::page_map::Address;

/// Guest address randomisation, opt-in (ADR-0125 addendum 2026-12-13):
/// with `WARPINE_ASLR=1` a process's allocator starts at a random page
/// above `DYNAMIC_ALLOC_BASE`, so the addresses of its allocations (its
/// heap, its DLLs, its threads' stacks) differ from run to run. Off by
/// default: every layout stays deterministic, as ADR-0125 decided.
pub const ASLR_ENV: &str = "WARPINE_ASLR";
/// The largest slide (16 MB of the allocator's 120 MB, so 104 MB stay for
/// a program), in steps of a page: 4096 starts, 12 bits (Warpine's own
/// choice, unverified).
pub const ASLR_MAX_SLIDE: u32 = 16 << 20;
/// A slide's step: a page, the allocator's granularity.
pub const ASLR_SLIDE_STEP: u32 = 4096;

const _: () = assert!((super::constants::DYNAMIC_ALLOC_BASE as u64 + ASLR_MAX_SLIDE as u64)
    < (super::constants::DYNAMIC_ALLOC_END as u64) && ASLR_MAX_SLIDE.is_multiple_of(ASLR_SLIDE_STEP));
// At most slid, 100 MB and more of the allocator stay for a program.
const _: () = assert!(super::constants::DYNAMIC_ALLOC_END - (super::constants::DYNAMIC_ALLOC_BASE + ASLR_MAX_SLIDE) >= 100 << 20);

/// The allocator's start for random value `random`: `DYNAMIC_ALLOC_BASE`
/// plus a page-aligned slide below `ASLR_MAX_SLIDE`.
pub const fn alloc_base_for(random: u64) -> u32 {
    let steps = (ASLR_MAX_SLIDE / ASLR_SLIDE_STEP) as u64;
    super::constants::DYNAMIC_ALLOC_BASE + (random % steps) as u32 * ASLR_SLIDE_STEP
}

/// The allocator's start for a process whose `WARPINE_ASLR` is `setting`:
/// slid by `random()` only for `"1"`.
pub fn alloc_base_from(setting: Option<&str>, random: impl FnOnce() -> u64) -> u32 {
    if setting == Some("1") { alloc_base_for(random()) } else { super::constants::DYNAMIC_ALLOC_BASE }
}

/// This process's allocator start (`WARPINE_ASLR`, read from the host
/// environment, which every Warpine process passes on, so each child
/// draws its own). The random value is the operating system's: Rust's
/// hash keys come from `getrandom`, which needs no file and no `unsafe`.
pub fn process_alloc_base() -> u32 {
    let setting = std::env::var(ASLR_ENV).ok();
    let base = alloc_base_from(setting.as_deref(), || {
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u32(std::process::id());
        h.finish()
    });
    if base != super::constants::DYNAMIC_ALLOC_BASE {
        log::info!("guest ASLR: the allocator starts at {base:#x}");
    }
    base
}

pub struct MemoryManager<A: Address = u32> {
    /// Allocated blocks: base to size (whole pages). Ordered, so the block
    /// holding an address is one range lookup (ADR-0203 addendum: O(log n)
    /// a call at any number of blocks).
    allocated: BTreeMap<A, A>,
    /// Free blocks below `next_free`: base to size, never two adjacent
    /// (a freed block is merged with its free neighbours).
    free: BTreeMap<A, A>,
    /// The same free blocks by `(size, base)`: the smallest that fits is
    /// one range lookup (best fit, the lowest address among equals).
    free_by_size: BTreeSet<(A, A)>,
    pub next_free: A,
    limit: A,
    /// Bytes past `limit` that only [`Self::alloc_record`] may use.
    reserve: A,
    /// The highest address ever handed out: memory below it may hold what
    /// an earlier allocation left (`next_free` drops when the top block is
    /// freed).
    high_water: A,
    /// Allocations and frees not in the page tables yet (ADR-0114):
    /// `(address, bytes, allocated)`, in order.
    pending: Vec<(A, A, bool)>,
    /// Set while `pending` holds something; the vCPU loops look at it
    /// without the lock.
    pending_flag: Arc<std::sync::atomic::AtomicBool>,
    /// Blocks Warpine allocated for itself in the program's memory (TIBs,
    /// thread stacks, exception records, a module's objects, container
    /// arenas), by address: the program's memory calls refuse them
    /// (ADR-0193 rule 3).
    warpine_owned: std::collections::HashSet<A>,
    /// Blocks a `DosFreeMem` has checked and is freeing: a second free of
    /// the same block is refused, so it cannot free whatever is given the
    /// address after the first (code review 2026-12-12).
    freeing: std::collections::HashSet<A>,
    /// Of `warpine_owned`, the blocks that are the program's memory to
    /// change, though Warpine frees them (a module's objects and segments,
    /// with the module; a thread's stack, with the thread): `DosSetMem` on
    /// its own objects or stack, a DLL's local heap through `DosSubSetMem`.
    /// Only `DosFreeMem` refuses them.
    program_changes: std::collections::HashSet<A>,
}

impl<A: Address> MemoryManager<A> {
    pub fn new(base: A, limit: A) -> Self {
        MemoryManager {
            allocated: BTreeMap::new(),
            free: BTreeMap::new(),
            free_by_size: BTreeSet::new(),
            next_free: base,
            limit,
            reserve: A::ZERO,
            high_water: base,
            pending: Vec::new(),
            pending_flag: Arc::default(),
            warpine_owned: std::collections::HashSet::new(),
            freeing: std::collections::HashSet::new(),
            program_changes: std::collections::HashSet::new(),
        }
    }

    /// Keep the last `bytes` of the region for exception records
    /// ([`Self::alloc_record`]). Before the first allocation.
    pub fn with_record_reserve(mut self, bytes: A) -> Self {
        (self.limit, self.reserve) = (self.limit - bytes, bytes);
        self
    }

    /// How many blocks are the program's, Warpine's own not counted.
    pub fn program_blocks(&self) -> usize { self.allocated.len().saturating_sub(self.warpine_owned.len()) }

    /// How many entries `check_invariants` walks.
    pub fn table_size(&self) -> usize { self.allocated.len() + self.free.len() }

    /// The allocator's invariants (ADR-0193 rule 8): allocated and free
    /// blocks within the region and below `next_free`, none overlapping
    /// another, no two free blocks adjacent, the size index the same as
    /// the free blocks, and every Warpine-owned mark on an allocated block.
    pub fn check_invariants(&self) -> Result<(), String> {
        let mut spans: Vec<(A, A, &str)> = self.allocated.iter().map(|(&a, &n)| (a, n, "allocated"))
            .chain(self.free.iter().map(|(&a, &n)| (a, n, "free"))).collect();
        spans.sort_unstable();
        for w in spans.windows(2) {
            let (a, an, ak) = w[0];
            let (b, _, bk) = w[1];
            if a.checked_add(an).is_none_or(|end| end > b) {
                return Err(format!("{ak} block {a:#x} (+{an:#x}) overlaps {bk} block {b:#x}"));
            }
            if ak == "free" && bk == "free" && a + an == b {
                return Err(format!("free blocks {a:#x} and {b:#x} are adjacent, not merged"));
            }
        }
        if let Some(&(a, n, k)) = spans.iter().find(|&&(a, n, _)| a.checked_add(n).is_none_or(|e| e > self.next_free.max(self.high_water))) {
            return Err(format!("{k} block {a:#x} (+{n:#x}) past the allocator's end"));
        }
        if let Some((&a, &n)) = self.free.iter().next_back().filter(|&(&a, &n)| a + n == self.next_free) {
            return Err(format!("free block {a:#x} (+{n:#x}) ends at the bump pointer, not given back to it"));
        }
        if self.free_by_size.len() != self.free.len()
            || self.free_by_size.iter().any(|&(n, a)| self.free.get(&a) != Some(&n)) {
            return Err("the free blocks' size index differs from the free blocks".into());
        }
        if let Some(o) = self.warpine_owned.iter().find(|&&o| !self.allocated.contains_key(&o)) {
            return Err(format!("Warpine-owned mark {o:#x} on no allocated block"));
        }
        Ok(())
    }

    /// The allocated block holding `addr`: its base and size.
    fn block_holding(&self, addr: A) -> Option<(A, A)> {
        self.allocated.range(..=addr).next_back()
            .filter(|&(&b, &n)| b.checked_add(n).is_none_or(|end| addr < end))
            .map(|(&b, &n)| (b, n))
    }

    fn insert_free(&mut self, addr: A, size: A) {
        self.free.insert(addr, size);
        self.free_by_size.insert((size, addr));
    }

    fn remove_free(&mut self, addr: A) -> Option<A> {
        let size = self.free.remove(&addr)?;
        self.free_by_size.remove(&(size, addr));
        Some(size)
    }

    /// Give `addr..addr + size` to the free blocks: merged with a free
    /// neighbour on either side, and back to the bump pointer when it ends
    /// there.
    fn release(&mut self, mut addr: A, mut size: A) {
        if let Some((&prev, &n)) = self.free.range(..addr).next_back() && prev + n == addr {
            self.remove_free(prev);
            addr = prev;
            size += n;
        }
        if let Some(n) = self.remove_free(addr + size) {
            size += n;
        }
        if addr + size == self.next_free {
            self.next_free = addr;
        } else {
            self.insert_free(addr, size);
        }
    }

    /// Mark the block at `addr` as Warpine's own: `DosFreeMem` refuses it
    /// (ADR-0193 rule 3). Unmarked when it is freed.
    pub fn keep_from_program(&mut self, addr: A) {
        if self.block_size(addr).is_some() { self.warpine_owned.insert(addr); }
    }

    /// A block for Warpine itself, marked in the same hold as it is made:
    /// marked after, a program's `DosFreeMem` could take it in between.
    pub fn alloc_kept(&mut self, size: A) -> Option<A> {
        let addr = self.alloc(size)?;
        self.warpine_owned.insert(addr);
        Some(addr)
    }

    /// [`Self::alloc_kept`] for an exception's records, from the reserve
    /// when the program has used up its memory: its handlers run then too
    /// (OS/2 builds the records on the thread's stack), a C++ `bad_alloc`
    /// above all.
    pub fn alloc_record(&mut self, size: A) -> Option<A> {
        if let Some(addr) = self.alloc_kept(size) { return Some(addr); }
        self.limit += self.reserve;
        let addr = self.alloc_kept(size);
        self.limit = self.limit - self.reserve;
        addr
    }

    /// [`Self::alloc_kept`] at the start of a 64 KB tile.
    pub fn alloc_tile_kept(&mut self, size: A) -> Option<A> {
        let addr = self.alloc_tile_aligned(size)?;
        self.warpine_owned.insert(addr);
        Some(addr)
    }

    /// Start a program's `DosFreeMem` of the block at `addr`: true when it
    /// is one of the program's blocks that no other free is taking, which
    /// it is then marked as. [`Self::free_block`] ends the mark.
    pub fn begin_program_free(&mut self, addr: A) -> bool {
        self.block_size(addr).is_some() && !self.warpine_owned.contains(&addr) && self.freeing.insert(addr)
    }

    /// Mark a block made with [`Self::alloc_kept`] as one the program may
    /// change (a module's object, a thread's stack): still out of
    /// `DosFreeMem`'s reach, but not of `DosSetMem` / `DosSubSetMem`.
    pub fn let_program_change(&mut self, addr: A) {
        if self.warpine_owned.contains(&addr) { self.program_changes.insert(addr); }
    }

    /// Whether `addr` lies in a block Warpine keeps from the program's
    /// changes (`DosSetMem`, `DosSubSetMem`; ADR-0193 rule 3): its own
    /// blocks but those the program may change.
    pub fn in_warpine_block(&self, addr: A) -> bool {
        self.block_holding(addr)
            .is_some_and(|(b, _)| self.warpine_owned.contains(&b) && !self.program_changes.contains(&b))
    }

    /// Whether the block at `addr` is Warpine's own ([`Self::keep_from_program`]).
    pub fn is_warpine_owned(&self, addr: A) -> bool {
        self.warpine_owned.contains(&addr)
    }

    /// The flag set while allocations or frees wait for the page tables.
    pub fn pending_flag(&self) -> Arc<std::sync::atomic::AtomicBool> {
        Arc::clone(&self.pending_flag)
    }

    /// The allocations and frees since the last call, in order.
    pub fn take_pending(&mut self) -> Vec<(A, A, bool)> {
        self.pending_flag.store(false, std::sync::atomic::Ordering::Release);
        std::mem::take(&mut self.pending)
    }

    fn note(&mut self, addr: A, size: A, allocated: bool) {
        self.pending.push((addr, size, allocated));
        self.pending_flag.store(true, std::sync::atomic::Ordering::Release);
    }

    /// The largest block `alloc` could still give: a freed block or the
    /// space above the last allocation (`DosMemAvail`).
    pub fn largest_free(&self) -> A {
        let top = self.limit.saturating_sub(self.next_free);
        self.free_by_size.iter().rev().find(|&&(n, a)| a + n <= self.limit).map_or(top, |&(n, _)| n.max(top))
    }

    /// Whether `addr` lies in an allocated block.
    pub fn contains(&self, addr: A) -> bool {
        self.block_holding(addr).is_some()
    }

    /// The block `addr` lies in: its address and size.
    pub fn block_at(&self, addr: A) -> Option<(A, A)> { self.block_holding(addr) }

    /// Whether `addr` lies in memory this allocator has and nobody holds.
    pub fn is_free(&self, addr: A) -> bool {
        (addr >= self.next_free && addr < self.limit + self.reserve)
            || self.free.range(..=addr).next_back().is_some_and(|(&b, &n)| addr - b < n)
    }

    pub fn alloc(&mut self, size: A) -> Option<A> {
        self.alloc_reporting(size).map(|(addr, _)| addr)
    }

    /// Take `addr..addr + size` as an allocated block.
    fn take(&mut self, addr: A, size: A) {
        self.allocated.insert(addr, size);
        self.note(addr, size, true);
    }

    /// [`Self::alloc`] at the start of a 64 KB tile, so that a tiled
    /// selector addresses the block at offset 0 (`OBJ_TILE`, the VIO video
    /// buffer). The space skipped to reach the tile goes to
    /// the free list.
    pub fn alloc_tile_aligned(&mut self, size: A) -> Option<A> {
        let tile = A::from_u32(super::constants::TILE_SIZE);
        let size_pages = size.page_round_up()?;
        if size_pages == A::ZERO { return None; }
        // A freed block holding a tile-aligned run of `size`: what lies
        // before and after the run stays free. Rare: a walk of the free blocks.
        let fit = self.free.iter().find_map(|(&b, &n)| {
            let a = b.checked_next_multiple_of(tile)?;
            a.checked_add(size_pages).filter(|&e| e <= b + n && e <= self.limit).map(|_| (b, n, a))
        });
        if let Some((b, n, addr)) = fit {
            self.remove_free(b);
            if addr > b { self.insert_free(b, addr - b); }
            let end = addr + size_pages;
            if end < b + n { self.insert_free(end, b + n - end); }
            self.take(addr, size_pages);
            return Some(addr);
        }
        let aligned = self.next_free.checked_next_multiple_of(tile)?;
        let end = aligned.checked_add(size_pages)?;
        if end > self.limit { return None; }
        // The space skipped to reach the tile, merged with a free block
        // before it.
        if aligned > self.next_free { self.release_gap(self.next_free, aligned - self.next_free); }
        self.next_free = end;
        self.take(aligned, size_pages);
        self.high_water = self.high_water.max(end);
        Some(aligned)
    }

    /// A gap below the bump pointer to the free blocks, merged with a free
    /// block ending where it starts (it never reaches the pointer).
    fn release_gap(&mut self, mut addr: A, mut size: A) {
        if let Some((&prev, &n)) = self.free.range(..addr).next_back() && prev + n == addr {
            self.remove_free(prev);
            addr = prev;
            size += n;
        }
        self.insert_free(addr, size);
    }

    /// [`Self::alloc`], also telling the bytes that may hold what an
    /// earlier user left: the whole block when it was freed before
    /// (memory never handed out is still zero); 0 otherwise.
    /// A size of 0 gets nothing: its block would share an address with the
    /// next (code review 2026-12-06).
    pub fn alloc_reporting(&mut self, size: A) -> Option<(A, A)> {
        if size == A::ZERO { return None; }
        let size = size.page_round_up()?;
        // First, the smallest freed block that fits (best fit, the lowest
        // address among equals), split, its rest staying free.
        // One in the reserve is not for the program (`alloc_record`).
        if let Some(&(n, addr)) = self.free_by_size.range((size, A::ZERO)..).find(|&&(_, a)| a + size <= self.limit) {
            self.remove_free(addr);
            if n > size { self.insert_free(addr + size, n - size); }
            self.take(addr, size);
            return Some((addr, size));
        }
        // Otherwise bump-allocate
        let end = self.next_free.checked_add(size)?;
        if end > self.limit {
            return None;
        }
        let addr = self.next_free;
        self.take(addr, size);
        self.next_free = end;
        let stale = self.high_water.saturating_sub(addr).min(size);
        self.high_water = self.high_water.max(end);
        Some((addr, stale))
    }

    /// The size (whole pages) of the block allocated at `addr`.
    pub fn block_size(&self, addr: A) -> Option<A> {
        self.allocated.get(&addr).copied()
    }

    pub fn free(&mut self, addr: A) -> bool {
        self.free_block(addr).is_some()
    }

    /// Free the block at `addr`; its size (rounded to pages) when it was
    /// one. Merged with free neighbours, so freed space stays whole.
    pub fn free_block(&mut self, addr: A) -> Option<A> {
        self.freeing.remove(&addr);
        self.program_changes.remove(&addr);
        let size = self.allocated.remove(&addr)?;
        self.warpine_owned.remove(&addr);
        self.note(addr, size, false);
        FREED_HERE.with(|f| f.set(true));
        self.release(addr, size);
        Some(size)
    }
}

/// What a pipe-table handle leads to.
#[derive(Clone)]
pub enum PipeObject {
    /// An anonymous pipe end (`DosCreatePipe`): a host pipe.
    Host(Arc<File>),
    /// The server end of a named-pipe instance (`DosCreateNPipe`).
    Server(Arc<super::npipe::ServerInstance>),
    /// The client end of a named pipe (`DosOpen("\\PIPE\\…")`).
    Client(Arc<super::npipe::ClientEnd>),
}

/// One pipe-table handle: the pipe end and the handle's `DosQueryFHState`
/// flags (access mode, `OPEN_FLAGS_NOINHERIT` …).
#[derive(Clone)]
pub struct PipeHandle {
    pub obj: PipeObject,
    pub fh_state: u32,
}

impl PipeHandle {
    /// Whether a child process started by `DosExecPgm` inherits the handle.
    pub fn inheritable(&self) -> bool {
        self.fh_state & super::constants::OPEN_FLAGS_NOINHERIT == 0
    }
}

/// The pipe table: pipe ends by handle number. The numbers come from the
/// process's one handle space (`DriveManager::reserve_pipe_handle`, via
/// `Loader::add_pipe_handle`).
pub struct HandleManager {
    handles: HashMap<u32, PipeHandle>,
}

/// Handle numbers from here on are never files (`DosDupHandle` refuses to
/// put a file there); pipes take numbers from the shared handle space.
pub const PIPE_HANDLE_BASE: u32 = 0x1000;

impl Default for HandleManager {
    fn default() -> Self { Self::new() }
}

impl HandleManager {
    /// How many pipe handles it holds (ADR-0193 rule 6's table test).
    pub fn table_size(&self) -> usize { self.handles.len() }

    pub fn new() -> Self {
        HandleManager { handles: HashMap::new() }
    }

    pub fn entry(&self, h: u32) -> Option<&PipeHandle> {
        self.handles.get(&h)
    }

    pub fn entry_mut(&mut self, h: u32) -> Option<&mut PipeHandle> {
        self.handles.get_mut(&h)
    }

    /// The host pipe of an anonymous-pipe handle (shared, so a blocking
    /// read or write runs without the manager's lock).
    pub fn host_file(&self, h: u32) -> Option<Arc<File>> {
        match self.handles.get(&h).map(|e| &e.obj) {
            Some(PipeObject::Host(f)) => Some(f.clone()),
            _ => None,
        }
    }

    /// Whether `h` is open in the pipe table.
    pub fn contains(&self, h: u32) -> bool {
        self.handles.contains_key(&h)
    }

    /// Whether a handle still names pipe end `obj`.
    pub fn holds(&self, obj: &PipeObject) -> bool {
        self.handles.values().any(|e| match (&e.obj, obj) {
            (PipeObject::Host(a), PipeObject::Host(b)) => Arc::ptr_eq(a, b),
            (PipeObject::Server(a), PipeObject::Server(b)) => Arc::ptr_eq(a, b),
            (PipeObject::Client(a), PipeObject::Client(b)) => Arc::ptr_eq(a, b),
            _ => false,
        })
    }

    /// Put `entry` at handle number `h` (what `DosDupHandle` does).
    pub fn replace(&mut self, h: u32, entry: PipeHandle) {
        self.handles.insert(h, entry);
    }

    pub fn close(&mut self, h: u32) -> bool {
        self.handles.remove(&h).is_some()
    }

    /// The connections its named-pipe handles lead to.
    pub fn connections(&self) -> Vec<Arc<super::npipe::Conn>> {
        self.handles.values().filter_map(|e| match &e.obj {
            PipeObject::Host(_) => None,
            PipeObject::Server(s) => s.conn(),
            PipeObject::Client(c) => Some(c.conn.clone()),
        }).collect()
    }

    /// The numbers it holds, sorted.
    pub fn numbers(&self) -> Vec<u32> {
        let mut n: Vec<u32> = self.handles.keys().copied().collect();
        n.sort_unstable();
        n
    }

    /// Every open handle, for passing to a child process.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &PipeHandle)> {
        self.handles.iter().map(|(h, e)| (*h, e))
    }

    pub fn flush_all(&mut self) {
        use std::io::Write;
        for entry in self.handles.values() {
            if let PipeObject::Host(f) = &entry.obj {
                let _ = (&**f).flush();
            }
        }
    }
}

/// A child [`ProcessManager::reap_discarded`] forgot.
#[derive(Debug)]
pub struct ReapedChild {
    /// Its OS/2 process id.
    pub pid: u32,
    /// Its host process id.
    pub host: u32,
    pub status: std::process::ExitStatus,
}

pub struct ProcessManager {
    pub current_disk: u8,     // 1=A, 2=B, 3=C (default)
    pub children: HashMap<u32, std::process::Child>,
    /// The children with their ids that a call waits for from their start:
    /// `EXEC_SYNC`'s, and those of the built-in CMD.EXE's command line.
    foreground: Vec<(u32, std::sync::Arc<super::host_signal::ProcessHandle>)>,
    /// Background relay threads that forward child stdout to the parent VioManager.
    /// Keyed by the same PID used in `children`.  Must be joined after the child
    /// exits so no output is lost and the thread is properly reaped.
    relay_threads: HashMap<u32, std::thread::JoinHandle<()>>,
    /// Children whose result is discarded (`EXEC_ASYNC`, `EXEC_BACKGROUND`):
    /// forgotten by [`Self::reap_discarded`] once they end.
    discarded: std::collections::HashSet<u32>,
    next_pid: u32,
}

impl Default for ProcessManager {
    fn default() -> Self { Self::new() }
}

impl ProcessManager {
    pub fn new() -> Self {
        ProcessManager {
            current_disk: 3, // C:
            children: HashMap::new(),
            foreground: Vec::new(),
            relay_threads: HashMap::new(),
            discarded: std::collections::HashSet::new(),
            next_pid: super::constants::FIRST_CHILD_PROCESS_ID,
        }
    }

    /// `child`, with the id `pid`, runs and is waited for.
    pub fn runs(&mut self, pid: u32, child: &std::process::Child) {
        self.foreground.retain(|(_, p)| !p.wait_exit(std::time::Duration::ZERO));
        self.foreground.extend(super::host_signal::ProcessHandle::open(child.id()).map(|p| (pid, std::sync::Arc::new(p))));
    }

    /// The children waited for now.
    pub fn foreground(&self) -> &[(u32, std::sync::Arc<super::host_signal::ProcessHandle>)] { &self.foreground }

    /// Those too, which are asked to end now.
    pub fn end_foreground(&mut self) -> Vec<(u32, std::sync::Arc<super::host_signal::ProcessHandle>)> { std::mem::take(&mut self.foreground) }

    /// Whether child `host`, waited for, was not asked to end yet; it is now.
    pub fn ends(&mut self, host: u32) -> bool {
        let before = self.foreground.len();
        self.foreground.retain(|(_, p)| p.host() != host);
        self.foreground.len() < before
    }

    /// Track a child process under a new id of this process's own
    /// numbering, returning it.
    pub fn add_child(&mut self, child: std::process::Child) -> u32 {
        let pid = self.alloc_pid(&[]);
        self.children.insert(pid, child);
        pid
    }

    /// Track child process `pid` (the id it was started with).
    pub fn insert_child(&mut self, pid: u32, child: std::process::Child) {
        self.children.insert(pid, child);
    }

    /// Track child process `pid` whose result nobody waits for.
    pub fn insert_child_discarding(&mut self, pid: u32, child: std::process::Child) {
        self.discarded.insert(pid);
        self.children.insert(pid, child);
    }

    /// Forget the children whose result is discarded and that have ended
    /// (reaping them), returning them; then the number of children still
    /// running.
    pub fn reap_discarded(&mut self) -> (Vec<ReapedChild>, usize) {
        let mut ended = Vec::new();
        let mut running = 0;
        let mut gone = Vec::new();
        for (&pid, child) in self.children.iter_mut() {
            match child.try_wait() {
                Ok(Some(status)) if self.discarded.contains(&pid) => {
                    ended.push(ReapedChild { pid, host: child.id(), status });
                    gone.push(pid);
                }
                Ok(Some(_)) => {}
                _ => running += 1,
            }
        }
        for pid in gone {
            self.children.remove(&pid);
            self.discarded.remove(&pid);
            // Its relay ends at the end of the child's output.
            drop(self.relay_threads.remove(&pid));
        }
        (ended, running)
    }

    /// The next id of this process's own numbering that is none of `avoid`
    /// and no child's (the fallback when the session cannot number
    /// processes, `inherit.rs`).
    pub fn alloc_pid(&mut self, avoid: &[u32]) -> u32 {
        loop {
            let pid = self.next_pid;
            self.next_pid = super::inherit::next_process_id(pid);
            if !avoid.contains(&pid) && !self.children.contains_key(&pid) {
                return pid;
            }
        }
    }

    /// Remove and return a child process by PID.
    pub fn take_child(&mut self, pid: u32) -> Option<std::process::Child> {
        self.discarded.remove(&pid);
        self.children.remove(&pid)
    }

    /// Store the relay thread handle for a child (keyed by PID).
    pub fn add_relay_thread(&mut self, pid: u32, handle: std::thread::JoinHandle<()>) {
        self.relay_threads.insert(pid, handle);
    }

    /// Remove and return the relay thread handle for a child (if any).
    pub fn take_relay_thread(&mut self, pid: u32) -> Option<std::thread::JoinHandle<()>> {
        self.relay_threads.remove(&pid)
    }

    /// A child that ended and whose result is kept (`EXEC_ASYNCRESULT`),
    /// for DosWaitChild with pid 0: its OS/2 pid, host pid and status (its
    /// exit code comes from `SharedState::child_exit_code`). Children whose
    /// result is discarded are left for [`Self::reap_discarded`] (code
    /// review 2026-12-08: DosWaitChild returned them).
    pub fn wait_any(&mut self) -> Option<(u32, u32, std::process::ExitStatus)> {
        let mut finished = None;
        for (&pid, child) in self.children.iter_mut() {
            if self.discarded.contains(&pid) { continue; }
            if let Ok(Some(status)) = child.try_wait() {
                finished = Some((pid, child.id(), status));
                break;
            }
        }
        let (pid, host, status) = finished?;
        self.children.remove(&pid);
        self.discarded.remove(&pid);
        Some((pid, host, status))
    }
}

/// A block from `DosAllocSharedMem`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedBlock {
    pub addr: u32,
    pub size: u32,
    /// The allocation flags (`PAG_*`, `OBJ_GETTABLE`, `OBJ_GIVEABLE` …).
    pub flags: u32,
    /// `\\SHAREMEM\\…` name (upper case), or none.
    pub name: Option<String>,
}

/// The shared memory blocks of the process, by address and by name.
pub struct SharedMemManager {
    blocks: HashMap<u32, SharedBlock>,
    named_blocks: HashMap<String, u32>,
}

impl Default for SharedMemManager {
    fn default() -> Self { Self::new() }
}

impl SharedMemManager {
    pub fn new() -> Self {
        SharedMemManager { blocks: HashMap::new(), named_blocks: HashMap::new() }
    }

    /// Record a block; a name is kept in upper case (names are not case
    /// sensitive).
    pub fn register(&mut self, mut block: SharedBlock) {
        if let Some(name) = &mut block.name {
            *name = name.to_ascii_uppercase();
            self.named_blocks.insert(name.clone(), block.addr);
        }
        self.blocks.insert(block.addr, block);
    }

    pub fn find_by_name(&self, name: &str) -> Option<u32> {
        self.named_blocks.get(&name.to_ascii_uppercase()).copied()
    }

    /// The block allocated at `addr`.
    pub fn block(&self, addr: u32) -> Option<&SharedBlock> {
        self.blocks.get(&addr)
    }

    /// The block `addr` lies in.
    pub fn containing(&self, addr: u32) -> Option<&SharedBlock> {
        self.blocks.values().find(|b| addr >= b.addr && addr - b.addr < b.size.next_multiple_of(super::constants::PAGE_SIZE))
    }

    /// Forget the block at `addr` (`DosFreeMem`); its name is free again.
    pub fn remove(&mut self, addr: u32) -> Option<SharedBlock> {
        let block = self.blocks.remove(&addr)?;
        if let Some(name) = &block.name {
            self.named_blocks.remove(name);
        }
        Some(block)
    }
}

pub use super::module_table::{DllManager, LoadedDll, ResourceManager, EXE_MODULE_KEY, EXE_RESOURCE_MODULE};

#[cfg(test)]
mod tests {
    /// Code review 2026-12-06: a size of 0 gets no block, which would share
    /// its address with the next.
    /// ADR-0193 rule 8: seeded random allocations, frees and Warpine-owned
    /// marks keep the allocator's invariants after every step.
    /// At 64 bits (ADR-0210): blocks larger than 4 GB, past it, merged and
    /// reused as at 32; a size past the width fails, never wraps.
    /// The reserve for exceptions' records stays theirs also when they are
    /// freed out of order: a program's allocation does not take it.
    #[test]
    fn the_record_reserve_is_not_given_to_the_program() {
        const PAGE: u32 = 0x1000;
        let mut m = MemoryManager::<u32>::new(0x1_0000, 0x1_0000 + 2 * PAGE).with_record_reserve(2 * PAGE);
        // (The reserve comes off the end of what it was given.)
        while m.alloc(PAGE).is_some() {}
        let (a, b) = (m.alloc_record(PAGE).unwrap(), m.alloc_record(PAGE).unwrap());
        m.free(a);
        assert_eq!((m.largest_free(), m.alloc(PAGE), m.alloc_tile_aligned(PAGE)), (0, None, None));
        assert_eq!(m.alloc_record(PAGE), Some(a));
        m.free(a);
        m.free(b);
        assert_eq!(m.alloc(PAGE), None);
    }

    #[test]
    fn the_allocator_works_at_64_bits() {
        const GB: u64 = 1 << 30;
        let mut mm = MemoryManager::<u64>::new(512 * GB, 640 * GB);
        let big = mm.alloc(5 * GB).expect("5 GB");
        assert_eq!(big, 512 * GB);
        let next = mm.alloc(6 * GB + 1).expect("6 GB and a byte");
        assert_eq!(mm.block_size(next), Some(6 * GB + 0x1000), "rounded up to a page");
        assert!(mm.contains(next + 6 * GB) && !mm.contains(next + 6 * GB + 0x1000));
        let top = mm.alloc(GB).unwrap();
        assert!(mm.free(big) && mm.free(next));
        assert_eq!(mm.check_invariants(), Ok(()));
        assert_eq!(mm.alloc(11 * GB), Some(big), "the two merged");
        assert!(mm.free(top));
        assert_eq!(mm.alloc(u64::MAX - 10), None, "past the width: refused");
        assert_eq!(mm.alloc(200 * GB), None, "past the limit");
        assert_eq!(mm.check_invariants(), Ok(()));
    }

    /// Freed neighbours merge, so freed space stays whole: three freed
    /// blocks side by side give one block of their size (they never did,
    /// and a large allocation failed beside enough free memory).
    #[test]
    fn freed_neighbours_merge_into_one_block() {
        let mut mm = MemoryManager::<u32>::new(0x10_0000, 0x20_0000);
        let [a, b, c, top] = [0x1000, 0x2000, 0x1000, 0x1000].map(|n| mm.alloc(n).expect("room"));
        assert!(mm.free(a) && mm.free(c) && mm.free(b), "freed out of order");
        assert_eq!(mm.check_invariants(), Ok(()));
        assert_eq!(mm.alloc(0x4000), Some(a), "the three as one block, at the first's place");
        assert!(mm.free(top));
        assert_eq!(mm.check_invariants(), Ok(()));
        // The top block went back to the bump pointer, and with it nothing
        // stays free above the merged block.
        assert_eq!(mm.next_free, a + 0x4000);
    }

    /// The smallest free block that fits is taken, the lowest among
    /// equals; a larger one stays whole for a larger allocation.
    #[test]
    fn allocations_take_the_smallest_block_that_fits() {
        let mut mm = MemoryManager::<u32>::new(0x10_0000, 0x40_0000);
        let big = mm.alloc(0x8000).unwrap();
        let _gap = mm.alloc(0x1000).unwrap();
        let small = mm.alloc(0x2000).unwrap();
        let _gap2 = mm.alloc(0x1000).unwrap();
        assert!(mm.free(big) && mm.free(small));
        assert_eq!(mm.alloc(0x2000), Some(small), "the 8 KB hole, not the 32 KB one");
        assert_eq!(mm.alloc(0x8000), Some(big), "the 32 KB one kept whole");
        assert_eq!(mm.largest_free(), 0x40_0000 - mm.next_free);
        assert_eq!(mm.check_invariants(), Ok(()));
    }

    /// Lookups cost O(log n): 100,000 blocks allocated, looked up and freed
    /// every other one, then the rest, well within a second (the linear
    /// lists took minutes at this count).
    #[test]
    fn many_blocks_cost_little_a_call() {
        const N: u32 = 100_000;
        let mut mm = MemoryManager::<u32>::new(0, N * 0x1000);
        let start = std::time::Instant::now();
        let blocks: Vec<u32> = (0..N).map(|_| mm.alloc(0x1000).expect("room")).collect();
        assert!(blocks.iter().all(|&b| mm.block_size(b) == Some(0x1000) && mm.contains(b + 0x800)));
        for &b in blocks.iter().step_by(2) { assert!(mm.free(b)); }
        assert_eq!(mm.table_size() as u32, N, "every other block free, none merged");
        for &b in blocks.iter().skip(1).step_by(2) { assert!(mm.free(b)); }
        assert_eq!((mm.table_size(), mm.next_free), (0, 0), "all merged back to the bump pointer");
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "took {:?}", start.elapsed());
    }

    #[test]
    fn random_allocations_keep_the_allocators_invariants() {
        let mut mm = MemoryManager::<u32>::new(0x10_0000, 0x40_0000);
        let mut live: Vec<u32> = Vec::new();
        let mut x = 0x2545_F491u32;
        for step in 0..5000 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            match x % 5 {
                0 | 1 => if let Some(a) = mm.alloc(1 + (x >> 8) % 0x6000) { live.push(a) },
                2 => if !live.is_empty() { let a = live.swap_remove((x >> 8) as usize % live.len()); assert!(mm.free(a)) },
                3 => if let Some(&a) = live.get((x >> 8) as usize % live.len().max(1)) { mm.keep_from_program(a) },
                _ => if let Some(a) = mm.alloc_tile_aligned(0x1_0000) { live.push(a) },
            }
            if let Err(e) = mm.check_invariants() { panic!("step {step}: {e}"); }
        }
    }

    #[test]
    fn a_zero_size_gets_no_block() {
        let mut m = super::MemoryManager::<u32>::new(0x0200_0000, 0x0300_0000);
        assert_eq!(m.alloc(0), None);
        let a = m.alloc(1).unwrap();
        assert_ne!(m.alloc(1), Some(a));
    }

    /// A tile-aligned block starts a 64 KB tile; the space skipped is
    /// handed out later.
    #[test]
    fn tile_aligned_blocks_start_a_tile() {
        use super::super::constants::TILE_SIZE;
        let mut m = super::MemoryManager::<u32>::new(0x0200_0000, 0x0300_0000);
        let a = m.alloc(4096).unwrap();
        let t = m.alloc_tile_aligned(100).unwrap();
        assert!(t.is_multiple_of(TILE_SIZE) && t > a, "{t:#x}");
        assert_eq!(m.alloc(4096), Some(a + 4096), "the gap is reused");
        let t2 = m.alloc_tile_aligned(TILE_SIZE).unwrap();
        assert_eq!(t2, t + TILE_SIZE);
        assert!(m.free(t2));
        assert_eq!(m.alloc_tile_aligned(TILE_SIZE), Some(t2), "a freed tile comes back");
        let mut full = super::MemoryManager::<u32>::new(0x0200_0000, 0x0200_1000);
        full.alloc(4096).unwrap();
        assert_eq!(full.alloc_tile_aligned(1), None, "no tile left");
    }

    use super::*;

    #[test]
    fn test_alloc_basic() {
        let mut mgr = MemoryManager::<u32>::new(0x1000, 0x10000);
        let a = mgr.alloc(100).unwrap();
        assert_eq!(a, 0x1000);
        // 100 bytes rounds up to 4096
        let b = mgr.alloc(100).unwrap();
        assert_eq!(b, 0x2000);
    }

    #[test]
    fn test_alloc_free_reuse() {
        let mut mgr = MemoryManager::<u32>::new(0x1000, 0x10000);
        let a = mgr.alloc(4096).unwrap();
        let _b = mgr.alloc(4096).unwrap();
        mgr.free(a);
        // Should reuse the freed block
        let c = mgr.alloc(4096).unwrap();
        assert_eq!(c, a);
    }

    #[test]
    fn test_alloc_free_coalesce_top() {
        let mut mgr = MemoryManager::<u32>::new(0x1000, 0x10000);
        let a = mgr.alloc(4096).unwrap();
        assert_eq!(mgr.next_free, 0x2000);
        mgr.free(a);
        // After freeing the top block, next_free should be reclaimed
        assert_eq!(mgr.next_free, 0x1000);
    }

    #[test]
    fn test_alloc_overflow() {
        let mut mgr = MemoryManager::<u32>::new(0xFFFFF000, 0xFFFFFFFF);
        // Requesting a size that would overflow u32 when adding 4095
        assert!(mgr.alloc(0xFFFFF000).is_none());
    }

    /// ADR-0125 addendum 2026-12-13: off unless WARPINE_ASLR is "1"; on,
    /// the start is a page within the slide's range, over its 4096 values.
    #[test]
    fn the_allocators_start_slides_only_when_asked() {
        use super::super::constants::DYNAMIC_ALLOC_BASE;
        for off in [None, Some("0"), Some(""), Some("yes")] {
            assert_eq!(alloc_base_from(off, || 12_345), DYNAMIC_ALLOC_BASE, "{off:?}: the fixed start");
        }
        let mut seen = std::collections::HashSet::new();
        for r in 0..20_000u64 {
            let b = alloc_base_for(r.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            assert!((DYNAMIC_ALLOC_BASE..DYNAMIC_ALLOC_BASE + ASLR_MAX_SLIDE).contains(&b) && b.is_multiple_of(4096));
            seen.insert(b);
        }
        assert_eq!(seen.len() as u32, ASLR_MAX_SLIDE / ASLR_SLIDE_STEP, "every start can be drawn");
        assert_ne!(alloc_base_from(Some("1"), || 1), alloc_base_from(Some("1"), || 2), "two draws, two starts");
    }

    /// With a slide, the allocator works as before above it: its first block
    /// at the start, a 64 KB-aligned block still made, the largest block
    /// the rest of the region, and nothing below the start.
    #[test]
    fn a_slid_allocator_allocates_above_its_start() {
        use super::super::constants::{DYNAMIC_ALLOC_BASE, DYNAMIC_ALLOC_END, TILE_SIZE};
        for r in [1u64, 15, 4095, 777] {
            let base = alloc_base_for(r);
            assert!(base > DYNAMIC_ALLOC_BASE);
            let mut m = MemoryManager::<u32>::new(base, DYNAMIC_ALLOC_END);
            assert_eq!(m.alloc(0x1000), Some(base));
            let tiled = m.alloc_tile_aligned(0x1000).expect("a tile-aligned block");
            assert!(tiled.is_multiple_of(TILE_SIZE) && tiled > base);
            let rest = DYNAMIC_ALLOC_END - m.next_free;
            assert!(m.alloc(rest).is_some(), "the rest of the region in one block");
            assert!(m.check_invariants().is_ok());
            assert!(!m.contains(DYNAMIC_ALLOC_BASE), "nothing below the start");
        }
    }

    #[test]
    fn test_alloc_exceeds_limit() {
        let mut mgr = MemoryManager::<u32>::new(0x1000, 0x3000);
        let _a = mgr.alloc(4096).unwrap();
        // Only room for one more page
        let _b = mgr.alloc(4096).unwrap();
        assert!(mgr.alloc(4096).is_none());
    }

    #[test]
    fn test_free_nonexistent() {
        let mut mgr = MemoryManager::<u32>::new(0x1000, 0x10000);
        assert!(!mgr.free(0x9999));
    }

    #[test]
    fn test_process_manager_defaults() {
        let mgr = ProcessManager::new();
        assert_eq!(mgr.current_disk, 3); // C:
    }

    #[test]
    fn test_shared_mem_manager() {
        let mut mgr = SharedMemManager::new();
        mgr.register(SharedBlock { addr: 0x5000, size: 4096, flags: 0x13,
            name: Some("\\SHAREMEM\\Test".to_string()) });
        assert_eq!(mgr.find_by_name("\\SHAREMEM\\TEST"), Some(0x5000), "names ignore case");
        assert_eq!(mgr.find_by_name("\\SHAREMEM\\OTHER"), None);
        assert_eq!(mgr.block(0x5000).map(|b| b.size), Some(4096));
        // Freeing the block frees its name.
        assert!(mgr.remove(0x5000).is_some());
        assert_eq!(mgr.find_by_name("\\SHAREMEM\\TEST"), None);
        assert!(mgr.remove(0x5000).is_none());
    }

    /// The pipe table: entries at chosen numbers, the inheritance flag.
    #[test]
    fn test_handle_manager_pipe_table() {
        let mut mgr = HandleManager::new();
        let (r, w) = std::io::pipe().unwrap();
        let host = |f: std::io::PipeReader| PipeHandle {
            obj: PipeObject::Host(Arc::new(File::from(std::os::fd::OwnedFd::from(f)))), fh_state: 0 };
        mgr.replace(3, host(r));
        mgr.replace(4, PipeHandle { obj: PipeObject::Host(Arc::new(File::from(std::os::fd::OwnedFd::from(w)))),
                                    fh_state: 1 });
        assert!(mgr.host_file(3).is_some());
        let entry = mgr.entry(4).unwrap().clone();
        assert!(entry.inheritable());
        mgr.replace(1, entry);
        assert!(mgr.contains(1));
        mgr.entry_mut(1).unwrap().fh_state |= crate::loader::constants::OPEN_FLAGS_NOINHERIT;
        assert!(!mgr.entry(1).unwrap().inheritable());
        assert!(mgr.entry(4).unwrap().inheritable(), "the duplicate has its own state");
        assert!(mgr.close(3));
        assert!(!mgr.close(3));
        assert_eq!(mgr.iter().count(), 2);
    }
}
