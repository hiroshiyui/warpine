// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The page states of a program's allocations (ADR-0114, ADR-0210): what
//! `DosAllocMem`, `DosSetMem`, `DosQueryMem` and a page fault read and
//! change, as runs of equal states, at 32-bit addresses or a WE program's
//! 64-bit ones. No guest memory and no page tables here (`vmem.rs` and
//! `we_ext.rs` carry the changes to those), so the fuzz target `page_map`
//! drives it as it is.

use std::collections::BTreeMap;
use std::ops::Range;

use super::constants::*;

/// An address width the allocator and page states work in (ADR-0210,
/// its second stage): `u32` for 32-bit programs and the WE
/// regions below 4 GB, `u64` for WE address space past it. Addresses and
/// sizes are both of it; arithmetic on them is checked where a guest's
/// value could overflow it.
pub trait Address:
    Copy + Ord + std::hash::Hash + std::fmt::Debug + std::fmt::LowerHex
    + std::ops::Add<Output = Self> + std::ops::Sub<Output = Self> + std::ops::AddAssign + 'static
{
    const ZERO: Self;
    /// A 32-bit value at this width.
    fn from_u32(v: u32) -> Self;
    fn checked_add(self, other: Self) -> Option<Self>;
    fn saturating_sub(self, other: Self) -> Self;
    fn checked_next_multiple_of(self, m: Self) -> Option<Self>;
    /// Up to whole 4 KB pages; None past the width.
    fn page_round_up(self) -> Option<Self>;
    /// At 64 bits.
    fn wide(self) -> u64;
    /// From 64 bits; None past this width.
    fn narrow(v: u64) -> Option<Self>;
}

macro_rules! address_width {
    ($t:ty) => {
        impl Address for $t {
            const ZERO: Self = 0;
            fn from_u32(v: u32) -> Self { v.into() }
            fn checked_add(self, other: Self) -> Option<Self> { <$t>::checked_add(self, other) }
            fn saturating_sub(self, other: Self) -> Self { <$t>::saturating_sub(self, other) }
            fn checked_next_multiple_of(self, m: Self) -> Option<Self> { <$t>::checked_next_multiple_of(self, m) }
            fn page_round_up(self) -> Option<Self> {
                let page = <$t>::from(PAGE_SIZE);
                <$t>::checked_add(self, page - 1).map(|v| v & !(page - 1))
            }
            fn wide(self) -> u64 { self.into() }
            fn narrow(v: u64) -> Option<Self> { <$t>::try_from(v).ok() }
        }
    };
}
address_width!(u32);
address_width!(u64);

/// What a process-table entry lets the guest do with its page (ADR-0114,
/// ADR-0131).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageAccess {
    /// Not present: reserved but not committed, or a guard page.
    None,
    Read,
    ReadWrite,
    /// Read and execute.
    ReadExec,
    /// Read, write and execute.
    ReadWriteExec,
}

impl PageAccess {
    /// The access a page of these permissions gives.
    pub fn of(read: bool, write: bool, exec: bool) -> PageAccess {
        match (read || write || exec, write, exec) {
            (false, _, _) => PageAccess::None,
            (true, false, false) => PageAccess::Read,
            (true, true, false) => PageAccess::ReadWrite,
            (true, false, true) => PageAccess::ReadExec,
            (true, true, true) => PageAccess::ReadWriteExec,
        }
    }
    pub fn present(self) -> bool { self != PageAccess::None }
    pub fn writable(self) -> bool { matches!(self, PageAccess::ReadWrite | PageAccess::ReadWriteExec) }
    pub fn executable(self) -> bool { matches!(self, PageAccess::ReadExec | PageAccess::ReadWriteExec) }
    /// The same access, executable as well when `exec`.
    pub fn with_exec(self, exec: bool) -> PageAccess {
        if !self.present() { return PageAccess::None; }
        PageAccess::of(true, self.writable(), self.executable() || exec)
    }
    /// Whether going from `self` to `new` takes any permission away (a TLB
    /// may hold the old entry).
    pub fn loses_to(self, new: PageAccess) -> bool {
        (self.present() && !new.present()) || (self.writable() && !new.writable())
            || (self.executable() && !new.executable())
    }
}

/// The flags `DosSetMem` takes (`fSET`, and `PAG_GUARD`).
const SET_FLAGS: u32 = PAG_COMMIT | PAG_DECOMMIT | PAG_DEFAULT | FPERM | PAG_GUARD;
/// What a page's state keeps: its access, guard and commit bits.
const STATE_BITS: u32 = FPERM | PAG_GUARD | PAG_COMMIT;
/// A page whose process-table entry changes: its address and new access.
pub type Change<A = u32> = (A, PageAccess);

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

    /// A map of the executable objects alone, no allocation in it.
    pub fn code_only(&self) -> Self {
        PageMap { executable: self.executable.clone(), ..Default::default() }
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

    /// Whether a call may read and write for the program at `addr`, on a page that
    /// is not present: a guard page, and a thread's stack below its
    /// committed part, where Warpine builds frames; not memory reserved
    /// only. None outside every tracked allocation.
    pub fn serves_a_call(&self, addr: A) -> Option<bool> {
        let (base, region) = self.find(addr)?;
        Some(region.stack || committed(region.pages.get(index_of(base, addr))))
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
        // A reserved page keeps no access of its own, as a decommitted one:
        // `query` tells both alike, so they are one run.
        let state = if committed(flag) { flag & STATE_BITS } else { flag & PAG_GUARD };
        self.regions.insert(base, Region { pages: Runs::new(count, state), default: flag & FPERM, stack: false, exhausted: false });
        if count == 0 { Vec::new() } else { vec![(base, count, access_of(state))] }
    }

    /// Track the memory from `base` on that no allocation of the map holds:
    /// each run of pages (bytes, state) of `runs`, up to the next one. Its
    /// first page's access is what `PAG_DEFAULT` stands for.
    pub fn adopt(&mut self, base: A, runs: &[(A, u32)]) {
        let pages_in = |bytes: A| (bytes.wide() / u64::from(PAGE_SIZE)) as usize;
        let room = self.next_base(base).map_or(usize::MAX, |next| index_of(base, next));
        let count = runs.iter().map(|r| pages_in(r.0)).sum::<usize>().min(room);
        if count == 0 || self.contains(base) { return; }
        let mut pages = Runs::new(count, 0);
        let mut at = 0;
        for &(bytes, state) in runs {
            let end = (at + pages_in(bytes)).min(count);
            pages.set(at..end, if committed(state) { state & STATE_BITS } else { 0 });
            at = end;
        }
        let default = runs.first().map_or(0, |r| r.1 & FPERM);
        self.regions.insert(base, Region { pages, default, stack: false, exhausted: false });
    }

    /// Where the tracked allocation before `addr` ends, if one lies there.
    pub fn end_before(&self, addr: A) -> Option<u64> {
        self.regions.range(..addr).next_back().map(|(&base, r)| r.end(base))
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

/// What `DosSetMem`'s `flag` asks pages to become: the state they get
/// (`usual`: the access `PAG_DEFAULT` stands for), None to decommit them.
pub fn set_request(flag: u32, usual: u32) -> Result<Option<u32>, u32> {
    if flag & !SET_FLAGS != 0 || flag & PAG_COMMIT != 0 && flag & PAG_DECOMMIT != 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    if flag & PAG_DECOMMIT != 0 {
        return if flag == PAG_DECOMMIT { Ok(None) } else { Err(ERROR_INVALID_PARAMETER) };
    }
    match if flag & PAG_DEFAULT != 0 { usual } else { flag & FPERM } {
        0 => Err(ERROR_INVALID_PARAMETER),
        access => Ok(Some(PAG_COMMIT | access | flag & PAG_GUARD)),
    }
}

/// `DosSetMem` on the pages of one region (see [`PageMap::set`]).
fn set_pages<A: Address>(base: A, region: &mut Region, addr: A, cb: A, flag: u32) -> Result<SetSpans<A>, u32> {
    if cb == A::ZERO { return Err(ERROR_INVALID_PARAMETER); }
    let request = set_request(flag, region.default)?;
    let first = index_of(base, addr);
    let last = addr.checked_add(cb - A::from_u32(1)).map(|end| index_of(base, end));
    let Some(last) = last.filter(|&l| addr.wide().saturating_add(cb.wide()) <= region.end(base) && l < region.pages.len()) else {
        return Err(ERROR_CROSSES_OBJECT_BOUNDARY);
    };
    let pages = first..last + 1;
    // Committing committed pages, changing or decommitting others, is refused.
    let must_be_committed = flag & PAG_COMMIT == 0;
    if region.pages.within(pages.clone()).any(|(_, _, s)| committed(s) != must_be_committed) {
        return Err(ERROR_ACCESS_DENIED);
    }
    let new_state = request.unwrap_or(0);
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

#[cfg(test)]
mod tests {
    use super::*;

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

    /// `DosQueryMem` tells pages alike in every flag as one run: reserved
    /// ones never committed beside ones decommitted.
    #[test]
    fn reserved_and_decommitted_pages_are_one_run() {
        const BASE: u32 = 0x0300_0000;
        let rw = PAG_READ | PAG_WRITE;
        let mut map = PageMap::<u32>::default();
        map.allocate(BASE, 8 * PAGE_SIZE, rw);
        map.set(BASE + 2 * PAGE_SIZE, 2 * PAGE_SIZE, PAG_COMMIT | rw).unwrap().unwrap();
        assert_eq!(map.query(BASE, u32::MAX), Some((2 * PAGE_SIZE, rw | PAG_BASE)));
        map.set(BASE + 2 * PAGE_SIZE, 2 * PAGE_SIZE, PAG_DECOMMIT).unwrap().unwrap();
        assert_eq!(map.query(BASE, u32::MAX), Some((8 * PAGE_SIZE, rw | PAG_BASE)));
        assert_eq!(map.runs_total(), 1);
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
        assert_eq!(map.set_spans(BASE, SIZE + 1, PAG_COMMIT | rw), Some(Err(ERROR_CROSSES_OBJECT_BOUNDARY)), "a byte past the block");
        assert_eq!(map.set_spans(BASE + SIZE - page, u64::MAX, PAG_COMMIT | rw), Some(Err(ERROR_CROSSES_OBJECT_BOUNDARY)), "a length that wraps");
    }
}
