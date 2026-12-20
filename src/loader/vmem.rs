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

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use super::constants::*;
use super::managers::Address;
use super::mutex_ext::MutexExt;
use super::paging::{process_pte, process_pte_at, PageAccess};
use log::debug;

/// The flags `DosAllocMem` takes.
const ALLOC_FLAGS: u32 = FPERM | PAG_GUARD | PAG_COMMIT | OBJ_TILE | OBJ_ANY;
/// The flags `DosSetMem` takes (`fSET`, and `PAG_GUARD`).
const SET_FLAGS: u32 = PAG_COMMIT | PAG_DECOMMIT | PAG_DEFAULT | FPERM | PAG_GUARD;
/// What a page's state keeps: its access, guard and commit bits.
const STATE_BITS: u32 = FPERM | PAG_GUARD | PAG_COMMIT;
/// `DosQueryMem`'s flags for memory in use but out of the program's
/// reach: reserved (not `PAG_FREE`), not committed, no access (Warpine's
/// own choice for its supervisor-only areas, unverified).
const RESERVED_NO_ACCESS: u32 = 0;

/// A page whose process-table entry changes: its address and new access.
pub type Change<A = u32> = (A, PageAccess);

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

/// Page states as runs of equal states (ADR-0210 stage 5): a region of a
/// million pages in one state is one entry, so a WE program's gigabytes
/// reserved cost a few words, not one a page.
#[derive(Debug, Clone)]
struct Runs {
    len: usize,
    /// Each run's first page and its state; neighbouring runs differ.
    starts: BTreeMap<usize, u32>,
}

impl Runs {
    fn new(len: usize, state: u32) -> Self {
        Runs { len, starts: if len == 0 { BTreeMap::new() } else { BTreeMap::from([(0, state)]) } }
    }

    fn len(&self) -> usize { self.len }

    /// Page `i`'s state (`i` below `len`).
    fn get(&self, i: usize) -> u32 {
        *self.starts.range(..=i).next_back().expect("a run starts at page 0").1
    }

    /// Where the run holding page `i` ends (exclusive).
    fn run_end(&self, i: usize) -> usize {
        self.starts.range(i + 1..).next().map_or(self.len, |(&n, _)| n)
    }

    /// The runs within pages `range` (inside the region), clipped to it:
    /// their first page, end (exclusive) and state.
    fn within(&self, range: Range<usize>) -> impl Iterator<Item = (usize, usize, u32)> + '_ {
        let first = self.starts.range(..=range.start).next_back().map_or(range.start, |(&s, _)| s);
        let mut it = self.starts.range(first..range.end.max(first)).peekable();
        let len = self.len;
        std::iter::from_fn(move || {
            let (&s, &state) = it.next()?;
            let next = it.peek().map_or(len, |&(&n, _)| n);
            Some((s.max(range.start), next.min(range.end), state))
        })
        .filter(|&(a, b, _)| a < b)
    }

    /// Set pages `range` (inside the region) to `state`, joining equal
    /// neighbours.
    fn set(&mut self, range: Range<usize>, state: u32) {
        if range.is_empty() { return; }
        let after = (range.end < self.len).then(|| self.get(range.end));
        let inner: Vec<usize> = self.starts.range(range.start..range.end).map(|(&s, _)| s).collect();
        for s in inner { self.starts.remove(&s); }
        if let Some(a) = after { self.starts.insert(range.end, a); }
        if range.start.checked_sub(1).map(|p| self.get(p)) != Some(state) {
            self.starts.insert(range.start, state);
        }
        if after == Some(state) { self.starts.remove(&range.end); }
    }

    /// How many pages of `range` have a state `f` holds for.
    fn count(&self, range: Range<usize>, f: impl Fn(u32) -> bool) -> usize {
        self.within(range).filter(|&(_, _, s)| f(s)).map(|(a, b, _)| b - a).sum()
    }
}

/// One `DosAllocMem` allocation, or a thread's sparse stack: each page's
/// state (`PAG_*` bits), and the access it was allocated with
/// (`PAG_DEFAULT`).
#[derive(Debug, Clone)]
struct Region {
    pages: Runs,
    default: u32,
    /// A thread's sparse stack: it grows when touched below its committed
    /// part.
    stack: bool,
    /// `XCPT_UNABLE_TO_GROW_STACK` was raised for it already.
    exhausted: bool,
}

/// Stacks of fewer pages are committed whole.
pub const MIN_SPARSE_STACK_PAGES: u32 = 4;
/// The bottom pages of a sparse stack: touching them raises
/// `XCPT_UNABLE_TO_GROW_STACK` (once), leaving them for the handler.
const STACK_RESERVE_PAGES: usize = 2;

impl Region {
    fn end<A: Address>(&self, base: A) -> u64 {
        base.wide().saturating_add(self.pages.len() as u64 * u64::from(PAGE_SIZE))
    }

    fn all(&self) -> Range<usize> { 0..self.pages.len() }
}

/// Page `i`'s address in a region at `base` (inside it: its pages were
/// counted from a size of this width).
fn page_of<A: Address>(base: A, i: usize) -> A {
    A::narrow(base.wide() + i as u64 * u64::from(PAGE_SIZE)).expect("a page of the region lies within its width")
}

/// The index of the page holding `addr` in a region at `base`.
fn index_of<A: Address>(base: A, addr: A) -> usize {
    ((addr - base).wide() / u64::from(PAGE_SIZE)) as usize
}

/// What a page in `state` lets the guest do: executable only with
/// `PAG_EXECUTE` (ADR-0131).
fn access_of(state: u32) -> PageAccess {
    if state & PAG_COMMIT == 0 || state & PAG_GUARD != 0 || state & FPERM == 0 {
        PageAccess::None
    } else {
        PageAccess::of(true, state & PAG_WRITE != 0, state & PAG_EXECUTE != 0)
    }
}

/// Whether going from `old` to `new` takes access away (a TLB may hold
/// the old entry): presence, write or execute permission.
fn loses_access(old: PageAccess, new: PageAccess) -> bool {
    old.loses_to(new)
}

fn committed(state: u32) -> bool { state & PAG_COMMIT != 0 }

/// Pages whose entries change alike: the first one's address, how many,
/// and their new access (ADR-0210 stage 5: a change to a million pages is
/// one span, not a million entries).
pub type Span<A = u32> = (A, usize, PageAccess);

/// Each page of `spans` as its own change.
fn pages_of<A: Address>(spans: &[Span<A>]) -> Vec<Change<A>> {
    spans.iter().flat_map(|&(first, n, access)| (0..n).map(move |i| (page_of(first, i), access))).collect()
}

/// What `DosSetMem` changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SetOutcome<A = u32> {
    pub changes: Vec<Change<A>>,
    /// Pages committed now, which start zeroed.
    pub committed: Vec<A>,
    /// Pages decommitted now, whose memory goes (WE's frames, ADR-0210).
    pub decommitted: Vec<A>,
    /// Some page lost access: TLBs must be flushed.
    pub downgrade: bool,
}

/// What `DosSetMem` changed, in spans (see [`PageMap::set_spans`]).
#[derive(Debug, PartialEq, Eq)]
pub struct SetSpans<A = u32> {
    pub changes: Vec<Span<A>>,
    /// Runs of pages committed now: their first page and count.
    pub committed: Vec<(A, usize)>,
    /// Runs of pages decommitted now.
    pub decommitted: Vec<(A, usize)>,
    /// Some page lost access: TLBs must be flushed.
    pub downgrade: bool,
}

impl<A: Address> SetSpans<A> {
    /// Pages committed now.
    pub fn committed_count(&self) -> usize { self.committed.iter().map(|r| r.1).sum() }

    /// Pages decommitted now.
    pub fn decommitted_count(&self) -> usize { self.decommitted.iter().map(|r| r.1).sum() }

    fn into_pages(self) -> SetOutcome<A> {
        let each = |runs: &[(A, usize)]| runs.iter().flat_map(|&(first, n)| (0..n).map(move |i| page_of(first, i))).collect();
        SetOutcome {
            changes: pages_of(&self.changes),
            committed: each(&self.committed),
            decommitted: each(&self.decommitted),
            downgrade: self.downgrade,
        }
    }
}

/// What a page fault in tracked memory means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultKind {
    /// The page allows the access now (a TLB held an older entry): run
    /// the instruction again.
    Retry,
    /// A guard page, now without its guard: `XCPT_GUARD_PAGE_VIOLATION`.
    Guard,
    /// A thread's stack grew to its bottom pages, which are committed
    /// now: `XCPT_UNABLE_TO_GROW_STACK`, once.
    StackExhausted,
    /// Anything else: an access violation.
    Violation,
}

/// The page states of every `DosAllocMem` allocation of the process.
#[derive(Debug)]
pub struct PageMap<A: Address = u32> {
    regions: BTreeMap<A, Region>,
    /// The loaded modules' executable objects: start page to end (bytes,
    /// exclusive), for `DosQueryMem`'s `PAG_EXECUTE`.
    executable: BTreeMap<u32, u32>,
}

impl<A: Address> Default for PageMap<A> {
    fn default() -> Self { PageMap { regions: BTreeMap::new(), executable: BTreeMap::new() } }
}

impl PageMap<u32> {
    /// Record a module's executable object of `bytes` at `base`.
    pub fn mark_executable(&mut self, base: u32, bytes: u32) {
        let start = base & !(PAGE_SIZE - 1);
        let end = base.saturating_add(bytes);
        if end > start {
            self.executable.insert(start, end);
        }
    }

    /// Forget the executable object at `base` (its module was freed).
    pub fn forget_executable(&mut self, base: u32) {
        self.executable.remove(&(base & !(PAGE_SIZE - 1)));
    }

    /// Whether the page at `page` holds code of a loaded module.
    pub fn executable(&self, page: u32) -> bool {
        self.executable.range(..=page).next_back().is_some_and(|(_, &end)| page < end)
    }

    /// Record a thread's sparse stack of `size` bytes at `base` (ADR-0114,
    /// `STACK_SPARSE`): its top page committed, a guard page below it, the
    /// rest reserved. A stack of fewer than [`MIN_SPARSE_STACK_PAGES`]
    /// pages is not recorded (committed whole). Every page's entry.
    pub fn allocate_stack(&mut self, base: u32, size: u32) -> Vec<Change> {
        self.allocate_stack_committing(base, size, 1)
    }

    /// `allocate_stack` with its top `committed` pages committed (at least
    /// one; the guard page and one page below it always stay reserved, so
    /// the stack still grows and reaches its bottom as any other).
    pub fn allocate_stack_committing(&mut self, base: u32, size: u32, committed: usize) -> Vec<Change> {
        let count = (size / PAGE_SIZE) as usize;
        if count < MIN_SPARSE_STACK_PAGES as usize {
            return Vec::new();
        }
        let committed = committed.clamp(1, count - 2);
        let rw = PAG_READ | PAG_WRITE;
        let mut pages = Runs::new(count, 0);
        pages.set(count - committed..count, PAG_COMMIT | rw);
        pages.set(count - committed - 1..count - committed, PAG_COMMIT | rw | PAG_GUARD);
        self.regions.insert(base, Region { pages, default: rw, stack: true, exhausted: false });
        (0..count as u32).map(|i| (base + i * PAGE_SIZE,
                                   if i as usize >= count - committed { PageAccess::ReadWrite } else { PageAccess::None })).collect()
    }
}

impl<A: Address> PageMap<A> {
    /// The region holding `addr`.
    fn find(&self, addr: A) -> Option<(A, &Region)> {
        let (&base, region) = self.regions.range(..=addr).next_back()?;
        (addr.wide() < region.end(base)).then_some((base, region))
    }

    fn find_mut(&mut self, addr: A) -> Option<(A, &mut Region)> {
        let (&base, region) = self.regions.range_mut(..=addr).next_back()?;
        (addr.wide() < region.end(base)).then_some((base, region))
    }

    /// Every tracked allocation: its base and bytes (for invariant checks).
    pub fn spans(&self) -> impl Iterator<Item = (A, u64)> + '_ {
        self.regions.iter().map(|(&base, r)| (base, r.end(base) - base.wide()))
    }

    /// Whether `addr` lies in a tracked allocation.
    pub fn contains(&self, addr: A) -> bool {
        self.find(addr).is_some()
    }

    /// Whether the `cb` bytes at `addr` lie in one tracked allocation
    /// (what `set` asks of a range before it changes a page).
    pub fn holds(&self, addr: A, cb: A) -> bool {
        let Some((base, region)) = self.find(addr) else { return false };
        cb.wide() != 0 && addr.wide().checked_add(cb.wide()).is_some_and(|end| end <= region.end(base))
    }

    /// Where the first tracked allocation above `addr` starts: what
    /// bounds a free stretch.
    pub fn next_base(&self, addr: A) -> Option<A> {
        use std::ops::Bound::{Excluded, Unbounded};
        self.regions.range((Excluded(addr), Unbounded)).next().map(|(&base, _)| base)
    }

    /// The access the page holding `addr` allows now (its state's, not
    /// its entry's); None outside every tracked allocation.
    pub fn access_at(&self, addr: A) -> Option<PageAccess> {
        let (base, region) = self.find(addr)?;
        Some(access_of(region.pages.get(index_of(base, addr))))
    }

    /// How many pages of the allocation at `base` are committed.
    pub fn committed_pages(&self, base: A) -> Option<usize> {
        self.regions.get(&base).map(|r| r.pages.count(r.all(), committed))
    }

    /// How many pages of every tracked allocation are committed.
    pub fn committed_total(&self) -> usize {
        self.regions.values().map(|r| r.pages.count(r.all(), committed)).sum()
    }

    /// How many runs of equal states every tracked allocation holds (what
    /// the page states cost).
    pub fn runs_total(&self) -> usize {
        self.regions.values().map(|r| r.pages.starts.len()).sum()
    }

    /// Record an allocation of `size` bytes (whole pages) at `base` with
    /// `DosAllocMem`'s `flag`; every page's entry.
    pub fn allocate(&mut self, base: A, size: A, flag: u32) -> Vec<Change<A>> {
        pages_of(&self.allocate_spans(base, size, flag))
    }

    /// [`Self::allocate`], its entries as one span.
    pub fn allocate_spans(&mut self, base: A, size: A, flag: u32) -> Vec<Span<A>> {
        let count = size.wide().div_ceil(u64::from(PAGE_SIZE)) as usize;
        let state = flag & STATE_BITS;
        self.regions.insert(base, Region { pages: Runs::new(count, state), default: flag & FPERM, stack: false, exhausted: false });
        if count == 0 { Vec::new() } else { vec![(base, count, access_of(state))] }
    }

    /// Forget the allocation at `base`: its pages are not present any
    /// more, as free memory is not (phase 4). None: no allocation starts
    /// there.
    pub fn free(&mut self, base: A) -> Option<Vec<Change<A>>> {
        self.free_spans(base).map(|spans| pages_of(&spans))
    }

    /// [`Self::free`], its entries in spans.
    pub fn free_spans(&mut self, base: A) -> Option<Vec<Span<A>>> {
        let region = self.regions.remove(&base)?;
        Some(region.pages.within(region.all())
            .filter(|&(_, _, s)| access_of(s) != PageAccess::None)
            .map(|(a, b, _)| (page_of(base, a), b - a, PageAccess::None))
            .collect())
    }

    /// `DosSetMem` on `cb` bytes at `addr` with `flag`. None: `addr` is in
    /// no tracked allocation (the caller decides). Err: an OS/2 error.
    pub fn set(&mut self, addr: A, cb: A, flag: u32) -> Option<Result<SetOutcome<A>, u32>> {
        self.set_spans(addr, cb, flag).map(|r| r.map(SetSpans::into_pages))
    }

    /// [`Self::set`], what changed in spans.
    pub fn set_spans(&mut self, addr: A, cb: A, flag: u32) -> Option<Result<SetSpans<A>, u32>> {
        let (base, region) = self.find_mut(addr)?;
        Some(set_pages(base, region, addr, cb, flag))
    }

    /// `DosQueryMem` at `addr` for at most `cb` bytes: the bytes from the
    /// page holding `addr` whose pages have the same state, and their
    /// flags. None: `addr` is in no tracked allocation. Lengths are at
    /// the map's width: a run of 4 GB or more is told whole at 64 bits.
    pub fn query(&self, addr: A, cb: A) -> Option<(A, u32)> {
        let (base, region) = self.find(addr)?;
        let first = index_of(base, addr);
        let state = region.pages.get(first);
        let limit = usize::try_from(cb.wide().div_ceil(u64::from(PAGE_SIZE)).max(1)).unwrap_or(usize::MAX);
        let run = (region.pages.run_end(first) - first).min(limit);
        // A region's bytes fit its width; the largest whole pages if not.
        let bytes = (run as u64).checked_mul(u64::from(PAGE_SIZE)).and_then(A::narrow)
            .unwrap_or(A::from_u32(!(PAGE_SIZE - 1)));
        // An uncommitted page reports the access it was allocated with.
        let mut flags = if committed(state) { state } else { region.default | (state & PAG_GUARD) };
        if first == 0 {
            flags |= PAG_BASE;
        }
        Some((bytes, flags))
    }

    /// A page fault at `addr` (a write when `write`, an instruction fetch
    /// when `fetch`): what it means for a tracked page, and the entries
    /// that change (a guard taken off, a stack grown); None for a page in
    /// no tracked allocation.
    pub fn fault(&mut self, addr: A, write: bool, fetch: bool) -> Option<(FaultKind, Vec<Change<A>>)> {
        let (base, region) = self.find_mut(addr)?;
        let i = index_of(base, addr);
        let state = region.pages.get(i);
        let page = page_of(base, i);
        let a = access_of(state);
        // A fetch from a page without PAG_EXECUTE is never a stale entry.
        let allows = a.present() && (!write || a.writable()) && (!fetch || a.executable());
        // The entry is rewritten from the state: a stale TLB entry, or an
        // entry that disagrees with the state, cannot fault for ever.
        if allows {
            return Some((FaultKind::Retry, vec![(page, access_of(state))]));
        }
        // A fetch from a committed page without PAG_EXECUTE (ADR-0131): no
        // guard to take off, no stack to grow.
        if fetch && a.present() {
            return Some((FaultKind::Violation, vec![]));
        }
        if region.stack {
            return Some(grow_stack(base, region, i));
        }
        if state & PAG_GUARD != 0 && committed(state) {
            region.pages.set(i..i + 1, state & !PAG_GUARD);
            return Some((FaultKind::Guard, vec![(page, access_of(state & !PAG_GUARD))]));
        }
        Some((FaultKind::Violation, Vec::new()))
    }
}

/// A touch of page `i` of a sparse stack below its committed part: commit
/// every page from there up to the committed part, and make the page below
/// a guard page (Warpine commits any page touched, not only through the
/// guard page, since a frame may be larger than a page and Warpine writes
/// handler frames below the stack pointer itself). The bottom pages raise
/// `XCPT_UNABLE_TO_GROW_STACK` the first time.
fn grow_stack<A: Address>(base: A, region: &mut Region, i: usize) -> (FaultKind, Vec<Change<A>>) {
    let rw = PAG_COMMIT | PAG_READ | PAG_WRITE;
    let mut j = i;
    while j < region.pages.len() && region.pages.get(j) != rw {
        j += 1;
    }
    region.pages.set(i..j, rw);
    let changes = (i..j).map(|k| (page_of(base, k), PageAccess::ReadWrite)).collect();
    if i > 0 && !committed(region.pages.get(i - 1)) {
        region.pages.set(i - 1..i, rw | PAG_GUARD);
    }
    let kind = if i < STACK_RESERVE_PAGES && !region.exhausted {
        region.exhausted = true;
        FaultKind::StackExhausted
    } else {
        FaultKind::Retry
    };
    (kind, changes)
}

/// `DosSetMem` on the pages of one region (see [`PageMap::set`]).
fn set_pages<A: Address>(base: A, region: &mut Region, addr: A, cb: A, flag: u32) -> Result<SetSpans<A>, u32> {
    if cb == A::ZERO || flag & !SET_FLAGS != 0 || flag & PAG_COMMIT != 0 && flag & PAG_DECOMMIT != 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let first = index_of(base, addr);
    let last = addr.checked_add(cb - A::from_u32(1)).map(|end| index_of(base, end));
    let Some(last) = last.filter(|&l| addr.wide().saturating_add(cb.wide()) <= region.end(base) && l < region.pages.len()) else {
        return Err(ERROR_INVALID_ADDRESS);
    };
    let pages = first..last + 1;
    let access = if flag & PAG_DEFAULT != 0 { region.default } else { flag & FPERM };
    let guard = flag & PAG_GUARD;
    let new_state = if flag & PAG_DECOMMIT != 0 {
        if flag & !PAG_DECOMMIT != 0 {
            return Err(ERROR_INVALID_PARAMETER);
        }
        if region.pages.within(pages.clone()).any(|(_, _, s)| !committed(s)) {
            return Err(ERROR_ACCESS_DENIED);
        }
        0
    } else {
        if access == 0 {
            return Err(ERROR_INVALID_PARAMETER);
        }
        // Committing committed pages, or changing uncommitted ones, is refused.
        let must_be_committed = flag & PAG_COMMIT == 0;
        if region.pages.within(pages.clone()).any(|(_, _, s)| committed(s) != must_be_committed) {
            return Err(ERROR_ACCESS_DENIED);
        }
        PAG_COMMIT | access | guard
    };
    let mut out = SetSpans { changes: Vec::new(), committed: Vec::new(), decommitted: Vec::new(), downgrade: false };
    for (a, b, state) in region.pages.within(pages.clone()) {
        let (start, n) = (page_of(base, a), b - a);
        if !committed(state) && committed(new_state) {
            out.committed.push((start, n));
        }
        if committed(state) && !committed(new_state) {
            out.decommitted.push((start, n));
        }
        let (old, new) = (access_of(state), access_of(new_state));
        if old != new {
            out.downgrade |= loses_access(old, new);
            out.changes.push((start, n, new));
        }
    }
    region.pages.set(pages, new_state);
    Ok(out)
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
    /// A process without page tables (a 16-bit program at ring 0) only
    /// drops the record.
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
            self.shared.vmem.lock_or_recover().forget_executable(base);
            let size = self.shared.mem_mgr.lock_or_recover().block_size(base);
            if let Some(size) = size {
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
    /// `cb` bytes at `pb`. Memory `DosAllocMem` did not allocate (shared
    /// memory, the program's objects) is left as it is.
    pub fn dos_set_mem(&self, pb: u32, cb: u32, flag: u32) -> u32 {
        debug!("  DosSetMem(pb=0x{pb:08X}, cb=0x{cb:X}, flag=0x{flag:X})");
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
            None => return NO_ERROR,
            Some(Err(e)) => return e,
            Some(Ok(o)) => o,
        };
        for &page in &outcome.committed {
            self.write_out_bytes(page, &[0u8; PAGE_SIZE as usize]);
        }
        drop(vmem);
        self.apply_page_changes(&outcome.changes);
        if outcome.downgrade {
            self.flush_tlbs();
        }
        NO_ERROR
    }

    /// DosQueryMem (ordinal 306): the size of the run of pages at `pb`
    /// (at most `*pcb` bytes) with the same state, into `*pcb`, and their
    /// flags into `*pflag`.
    pub fn dos_query_mem(&self, pb: u32, pcb: u32, pflag: u32) -> u32 {
        debug!("  DosQueryMem(pb=0x{pb:08X})");
        let Some(cb) = self.guest_read::<u32>(pcb) else { return ERROR_INVALID_PARAMETER };
        if cb == 0 {
            return ERROR_INVALID_PARAMETER;
        }
        let (size, flags) = self.query_mem_low(pb, cb);
        debug!("  -> {size:#x} bytes, flags {flags:#x}");
        if self.guest_write::<u32>(pcb, size).is_none()
            || self.guest_write::<u32>(pflag, flags).is_none() {
            return ERROR_INVALID_PARAMETER;
        }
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
        if !self.guest_output_ok(pcb, 8) || ppb.abs_diff(pcb) < 8 { return ERROR_INVALID_PARAMETER; }
        let Ok(cb) = u32::try_from(cb) else { return ERROR_NOT_ENOUGH_MEMORY };
        let rc = self.dos_alloc_mem(ppb, cb, flag);
        if rc == NO_ERROR {
            // The size given, best effort: its place was writable above.
            let _ = self.guest_write::<u64>(pcb, u64::from(cb).next_multiple_of(u64::from(PAGE_SIZE)));
        }
        rc
    }

    /// `WrpSetMem(pb, pcb, flag)` of a 32-bit program (WARPINE.49):
    /// `DosSetMem` on `*pcb` bytes. A size past 4 GB is in no block
    /// below it: `ERROR_INVALID_ADDRESS`.
    pub fn wrp_set_mem(&self, pb: u32, pcb: u32, flag: u32) -> u32 {
        let Some(cb) = self.guest_read::<u64>(pcb) else { return ERROR_INVALID_PARAMETER };
        self.set_mem_low(pb, cb, flag)
    }

    /// `DosSetMem` below 4 GB with a 64-bit size.
    pub(crate) fn set_mem_low(&self, pb: u32, cb: u64, flag: u32) -> u32 {
        match u32::try_from(cb) {
            Ok(cb) => self.dos_set_mem(pb, cb, flag),
            Err(_) => ERROR_INVALID_ADDRESS,
        }
    }

    /// `WrpQueryMem(pb, pcb, pflag)` of a 32-bit program (WARPINE.50):
    /// `DosQueryMem` with its size a `ULONGLONG` at `pcb`.
    pub fn wrp_query_mem(&self, pb: u32, pcb: u32, pflag: u32) -> u32 {
        let Some(cb) = self.guest_read::<u64>(pcb).filter(|&cb| cb != 0) else { return ERROR_INVALID_PARAMETER };
        if !self.guest_output_ok(pcb, 8) || !self.guest_output_ok(pflag, 4) { return ERROR_INVALID_PARAMETER; }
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
        let code = PageMap { executable: self.shared.vmem.lock_or_recover().executable.clone(), ..Default::default() };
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

    /// Runs of page states (ADR-0210 stage 5) agree with one state a page
    /// through many changes, stay joined (no two neighbours equal), and a
    /// million pages in one state are one run.
    #[test]
    fn page_states_as_runs_match_one_word_a_page() {
        let len = 300;
        let mut runs = Runs::new(len, 0);
        let mut model = vec![0u32; len];
        let mut seed = 0x2545_F491_u64;
        let mut next = |m: u64| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed % m) as usize };
        for _ in 0..2000 {
            let a = next(len as u64);
            let b = (a + 1 + next(40)).min(len);
            let state = next(4) as u32;
            runs.set(a..b, state);
            model[a..b].fill(state);
            let (x, y) = (next(len as u64), next(len as u64));
            let range = x.min(y)..x.max(y) + 1;
            assert_eq!(runs.count(range.clone(), |s| s == 2), model[range.clone()].iter().filter(|&&s| s == 2).count());
            let pieces: Vec<_> = runs.within(range.clone()).collect();
            assert_eq!(pieces.first().map(|p| p.0), Some(range.start));
            assert_eq!(pieces.last().map(|p| p.1), Some(range.end));
            for (p, q, st) in pieces { assert!(model[p..q].iter().all(|&m| m == st)); }
        }
        for i in 0..len {
            assert_eq!(runs.get(i), model[i], "page {i}");
            assert_eq!(runs.run_end(i), (i..len).find(|&j| model[j] != model[i]).unwrap_or(len));
        }
        let states: Vec<u32> = runs.starts.values().copied().collect();
        assert!(states.windows(2).all(|w| w[0] != w[1]), "neighbouring runs differ");
        let mut big = Runs::new(1 << 20, PAG_READ);
        big.set(5..6, PAG_COMMIT | PAG_READ);
        big.set(5..6, PAG_READ);
        assert_eq!(big.starts.len(), 1, "a million pages, one run again");
    }

    const BASE: u32 = 0x0300_0000;
    const RW: u32 = PAG_COMMIT | PAG_READ | PAG_WRITE;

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
        assert_eq!(map.set(BASE, 3 * PAGE_SIZE, PAG_READ), Some(Err(ERROR_INVALID_ADDRESS)), "past the allocation");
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
        assert_eq!(map.set(base + 5 * GB - 0x1000, 0x2000, PAG_COMMIT | PAG_READ).unwrap(), Err(ERROR_INVALID_ADDRESS), "past its end");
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
        assert_eq!(l.wrp_set_mem(pb, pcb, PAG_READ), ERROR_INVALID_ADDRESS);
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
    }

    /// Lengths of 4 GB and more on a wide map (ADR-0210 addendum
    /// 2026-12-20): a block of 12 GB changed and asked about with
    /// arbitrary 64-bit offsets and lengths. Nothing wraps or panics, a
    /// change reaching past the block changes nothing, and the runs
    /// `query` tells always add up to the block.
    #[test]
    fn a_wide_map_takes_lengths_of_4_gb_and_more() {
        const GB: u64 = 1 << 30;
        const SIZE: u64 = 12 * GB;
        const BASE: u64 = 0x10_0000_0000;
        let page = u64::from(PAGE_SIZE);
        let rw = PAG_READ | PAG_WRITE;
        let mut map = PageMap::<u64>::default();
        map.allocate_spans(BASE, SIZE, rw);
        assert_eq!(map.query(BASE, u64::MAX), Some((SIZE, rw | PAG_BASE)), "one run of 12 GB");
        assert_eq!(map.query(BASE + 5 * GB + 7, 6 * GB), Some((6 * GB, rw)), "bounded by what was asked");
        let walk = |map: &PageMap<u64>| {
            let (mut at, mut committed) = (BASE, 0u64);
            while at < BASE + SIZE {
                let (n, flags) = map.query(at, u64::MAX).expect("inside the block");
                assert!(n >= page && n % page == 0 && at + n <= BASE + SIZE, "a run of whole pages inside the block: {n:#x} at {at:#x}");
                if flags & PAG_COMMIT != 0 { committed += n / page; }
                at += n;
            }
            assert_eq!(committed as usize, map.committed_total(), "the runs' committed pages are the map's");
        };
        // A fixed pseudo-random sequence (xorshift): offsets and lengths
        // over the whole 64-bit range, most of them near the block.
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; seed };
        for round in 0..2000 {
            let (a, b, c) = (next(), next(), next());
            let off = if a % 8 == 0 { a } else { a % (SIZE + 2 * GB) };
            let cb = match b % 8 { 0 => b, 1 => 0, 2 => u64::MAX - (b % page), _ => (b % (9 * GB)) + 1 };
            let flag = match c % 5 { 0 => PAG_COMMIT | rw, 1 => PAG_DECOMMIT, 2 => PAG_READ, 3 => PAG_COMMIT | PAG_READ | PAG_GUARD, _ => PAG_DEFAULT | PAG_COMMIT };
            let before = map.committed_total();
            let addr = BASE.wrapping_add(off);
            match map.set_spans(addr, cb, flag) {
                None => assert!(!map.contains(addr), "round {round}: only an address outside the block is nobody's"),
                Some(Err(_)) => assert_eq!(map.committed_total(), before, "round {round}: a refused change changes nothing"),
                Some(Ok(out)) => {
                    assert!(cb != 0 && off.checked_add(cb).is_some_and(|end| end <= SIZE), "round {round}: only a range inside the block");
                    assert_eq!(before + out.committed_count() - out.decommitted_count(), map.committed_total(), "round {round}");
                }
            }
            if round % 50 == 0 { walk(&map); }
        }
        walk(&map);
        // 5 GB committed in one change, decommitted in another.
        let mut map = PageMap::<u64>::default();
        map.allocate_spans(BASE, SIZE, rw);
        let out = map.set_spans(BASE + GB, 5 * GB, PAG_COMMIT | rw).unwrap().unwrap();
        assert_eq!((out.committed_count() as u64, map.committed_total() as u64), (5 * GB / page, 5 * GB / page));
        assert_eq!(map.query(BASE + GB, u64::MAX), Some((5 * GB, PAG_COMMIT | rw)));
        assert_eq!(map.set_spans(BASE + GB, 5 * GB, PAG_DECOMMIT).unwrap().unwrap().decommitted_count() as u64, 5 * GB / page);
        assert_eq!(map.set_spans(BASE, SIZE + 1, PAG_COMMIT | rw), Some(Err(ERROR_INVALID_ADDRESS)), "a byte past the block");
        assert_eq!(map.set_spans(BASE + SIZE - page, u64::MAX, PAG_COMMIT | rw), Some(Err(ERROR_INVALID_ADDRESS)), "a length that wraps");
    }
}
