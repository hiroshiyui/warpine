// SPDX-License-Identifier: GPL-3.0-or-later
//! The page states of a program's allocations (src/loader/page_map.rs,
//! ADR-0114, ADR-0210): the calls a guest makes on its memory, with the
//! addresses, lengths and flags it chooses, at 32 bits and at a WE
//! program's 64, held to a model that keeps one state a unit of pages.
//! What the map tells the page tables decides what a guest can reach, so
//! every answer, every span of changed entries and the count of runs must
//! be the model's.
#![no_main]

use std::collections::BTreeMap;

use libfuzzer_sys::fuzz_target;

/// What page_map.rs takes from src/loader/constants.rs: the same items,
/// with the same values.
mod constants {
    pub const PAGE_SIZE: u32 = 4096;
    pub const PAG_READ: u32 = 0x0001;
    pub const PAG_WRITE: u32 = 0x0002;
    pub const PAG_EXECUTE: u32 = 0x0004;
    pub const PAG_GUARD: u32 = 0x0008;
    pub const PAG_COMMIT: u32 = 0x0010;
    pub const PAG_DECOMMIT: u32 = 0x0020;
    pub const PAG_DEFAULT: u32 = 0x0400;
    pub const PAG_BASE: u32 = 0x0001_0000;
    pub const FPERM: u32 = PAG_EXECUTE | PAG_READ | PAG_WRITE;
    pub const ERROR_ACCESS_DENIED: u32 = 5;
    pub const ERROR_INVALID_PARAMETER: u32 = 87;
    pub const ERROR_CROSSES_OBJECT_BOUNDARY: u32 = 32798;
}

#[path = "../../src/loader/page_map.rs"]
#[allow(dead_code)]
mod page_map;

use constants::*;
use page_map::*;

/// Places blocks are allocated at, a stride apart: a block never overlaps
/// another, as the allocator gives none that does.
const SLOTS: u64 = 8;
/// The most units a block has.
const MAX_UNITS: usize = 16;
/// In an allocation's flag byte: a block that is adopted.
const ADOPT: u32 = 0x80;
/// Calls made for one input.
const MAX_CALLS: usize = 200;
const PAGE: u64 = PAGE_SIZE as u64;

/// Where a map's blocks lie. The last 32-bit block may end at 4 GB
/// exactly; a 64-bit one is up to 64 GB long.
struct Layout {
    first: u64,
    stride: u64,
    /// Pages in a unit, the choices.
    units: [u64; 3],
}
const NARROW: Layout = Layout { first: 0x8000_0000, stride: 1 << 28, units: [1, 16, 1 << 12] };
const WIDE: Layout = Layout { first: 0x80_0000_0000, stride: 1 << 36, units: [1, 1 << 12, 1 << 20] };

/// One block as the model has it: a state for every unit.
struct Block {
    unit: u64,
    default: u32,
    states: Vec<u32>,
}

impl Block {
    fn bytes(&self) -> u64 { self.states.len() as u64 * self.unit * PAGE }

    /// The unit past the run of equal states that holds unit `i`.
    fn run_end(&self, i: usize) -> usize {
        (i..self.states.len()).find(|&j| self.states[j] != self.states[i]).unwrap_or(self.states.len())
    }

    fn runs(&self) -> usize { 1 + self.states.windows(2).filter(|w| w[0] != w[1]).count() }

    fn count(&self, f: impl Fn(u32) -> bool) -> u64 {
        self.states.iter().filter(|&&s| f(s)).count() as u64 * self.unit
    }
}

/// What a state lets the guest do: (read, write, execute).
fn rights(state: u32) -> (bool, bool, bool) {
    let open = state & PAG_COMMIT != 0 && state & PAG_GUARD == 0 && state & FPERM != 0;
    (open, open && state & PAG_WRITE != 0, open && state & PAG_EXECUTE != 0)
}

fn rights_of(a: PageAccess) -> (bool, bool, bool) { (a.present(), a.writable(), a.executable()) }

/// The input's bytes, zeros after its end.
struct Input<'a>(&'a [u8]);

impl Input<'_> {
    fn byte(&mut self) -> u8 {
        let Some((&b, rest)) = self.0.split_first() else { return 0 };
        self.0 = rest;
        b
    }
    fn wide(&mut self) -> u64 { (0..8).fold(0, |v, _| v << 8 | u64::from(self.byte())) }
}

/// `DosSetMem`'s rules (Control Program Programming Reference): the new
/// state, or the error. `range`: the units named; None when the bytes do
/// not lie in the block.
fn new_state(block: &Block, range: Option<std::ops::Range<usize>>, cb: u64, flag: u32) -> Result<u32, u32> {
    let known = PAG_COMMIT | PAG_DECOMMIT | PAG_DEFAULT | FPERM | PAG_GUARD;
    if cb == 0 || flag & !known != 0 || flag & PAG_COMMIT != 0 && flag & PAG_DECOMMIT != 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let decommits = flag & PAG_DECOMMIT != 0;
    let access = if flag & PAG_DEFAULT != 0 { block.default } else { flag & FPERM };
    if if decommits { flag != PAG_DECOMMIT } else { access == 0 } { return Err(ERROR_INVALID_PARAMETER); }
    let range = range.ok_or(ERROR_CROSSES_OBJECT_BOUNDARY)?;
    if block.states[range].iter().any(|s| (s & PAG_COMMIT != 0) != (flag & PAG_COMMIT == 0)) { return Err(ERROR_ACCESS_DENIED); }
    if decommits { return Ok(0); }
    Ok(PAG_COMMIT | access | flag & PAG_GUARD)
}

/// The map's answers on the block at `base` are the model's: each run's
/// length and flags, from inside its first page.
fn check_block<A: Address>(map: &PageMap<A>, base: u64, block: &Block, within: u64) {
    let (mut i, mut last) = (0, None);
    while i < block.states.len() {
        let at = base + i as u64 * block.unit * PAGE;
        let end = block.run_end(i);
        let state = block.states[i];
        let mut flags = if state & PAG_COMMIT != 0 { state } else { block.default | state & PAG_GUARD };
        assert_ne!(last.replace(flags), Some(flags), "pages told alike are one run");
        if i == 0 { flags |= PAG_BASE; }
        let addr = A::narrow(at + within % PAGE).expect("inside the width");
        let most = A::narrow(u64::MAX).unwrap_or(A::from_u32(u32::MAX));
        let run = (end - i) as u64 * block.unit * PAGE;
        assert_eq!(map.query(addr, most).map(|(n, f)| (n.wide(), f)), Some((run, flags)));
        assert_eq!(map.query(addr, A::from_u32(1)).map(|r| r.0.wide()), Some(PAGE), "no more than was asked");
        assert_eq!(map.access_at(addr).map(rights_of), Some(rights(state)));
        i = end;
    }
}

fn run<A: Address>(layout: &Layout, mut input: Input) {
    let mut map = PageMap::<A>::default();
    let mut model: BTreeMap<u64, Block> = BTreeMap::new();
    let at = |v: u64| A::narrow(v);
    for _ in 0..MAX_CALLS {
        if input.0.is_empty() { break; }
        let (op, slot) = (input.byte(), u64::from(input.byte()) % SLOTS);
        let base = layout.first + slot * layout.stride;
        let within = u64::from(input.byte()) << 4 | u64::from(op >> 4);
        match op % 8 {
            // Allocate, in a free slot.
            0 | 1 => {
                if model.contains_key(&base) { continue; }
                let (shape, bits) = (input.byte(), u32::from(input.byte()));
                let unit = layout.units[usize::from(shape >> 4) % layout.units.len()];
                let units = usize::from(shape) % MAX_UNITS + 1;
                // An access, always: DosAllocMem refuses none before this.
                let perm = if bits & FPERM == 0 { PAG_READ } else { bits & FPERM };
                let flag = perm | bits & (PAG_GUARD | PAG_COMMIT);
                // Memory the map did not allocate, tracked as it is: some
                // committed units, then others or none.
                if bits & ADOPT != 0 {
                    let first = usize::from(shape >> 2) % units + 1;
                    let states: Vec<u32> = (0..units).map(|i| if i < first { PAG_COMMIT | perm } else { flag & !PAG_GUARD }).collect();
                    let bytes = |units: usize| at(units as u64 * unit * PAGE).unwrap();
                    let runs = [(bytes(first), PAG_COMMIT | perm), (bytes(units - first), flag & !PAG_GUARD)];
                    map.adopt(at(base).unwrap(), &runs[..if first == units { 1 } else { 2 }]);
                    let states = states.into_iter().map(|s| if s & PAG_COMMIT != 0 { s } else { 0 }).collect();
                    model.insert(base, Block { unit, default: perm, states });
                    continue;
                }
                // A page not committed has no access of its own.
                let state = if flag & PAG_COMMIT != 0 { flag } else { flag & PAG_GUARD };
                let block = Block { unit, default: perm, states: vec![state; units] };
                let spans = map.allocate_spans(at(base).unwrap(), at(block.bytes()).unwrap(), flag);
                assert_eq!(spans.len(), 1);
                assert_eq!((spans[0].0.wide(), spans[0].1 as u64 * PAGE, rights_of(spans[0].2)), (base, block.bytes(), rights(state)));
                model.insert(base, block);
            }
            // Free: at a block's start only.
            2 => {
                let off = if within % 4 == 0 { PAGE } else { 0 };
                let freed = map.free_spans(at(base + off).unwrap());
                if off != 0 || !model.contains_key(&base) {
                    assert!(freed.is_none(), "no allocation starts there");
                } else {
                    let block = model.remove(&base).unwrap();
                    let spans = freed.expect("the block");
                    assert!(spans.iter().all(|s| s.2 == PageAccess::None && s.0.wide() >= base
                        && s.0.wide() + s.1 as u64 * PAGE <= base + block.bytes()));
                    assert_eq!(spans.iter().map(|s| s.1 as u64).sum::<u64>(), block.count(|s| rights(s).0), "every page the guest reached");
                    assert_eq!(map.query(at(base).unwrap(), A::from_u32(1)), None);
                    continue;
                }
            }
            // A fault: blocks of single pages, whose guard goes page by page.
            3 => {
                let (i, how) = (usize::from(input.byte()), input.byte());
                let Some(block) = model.get_mut(&base).filter(|b| b.unit == 1) else { continue };
                let i = i % block.states.len();
                let (write, fetch) = (how % 3 == 1, how % 3 == 2);
                let page = base + i as u64 * PAGE;
                let (kind, changes) = map.fault(at(page + within % PAGE).unwrap(), write, fetch).expect("inside the block");
                let state = block.states[i];
                let (r, w, x) = rights(state);
                let expected = if r && (!write || w) && (!fetch || x) {
                    FaultKind::Retry
                } else if !r && state & PAG_COMMIT != 0 && state & PAG_GUARD != 0 {
                    block.states[i] = state & !PAG_GUARD;
                    FaultKind::Guard
                } else {
                    FaultKind::Violation
                };
                assert_eq!(kind, expected);
                if kind == FaultKind::Violation {
                    assert!(changes.is_empty(), "a violation opens nothing");
                } else {
                    assert_eq!(changes.len(), 1);
                    assert_eq!((changes[0].0.wide(), rights_of(changes[0].1)), (page, rights(block.states[i])));
                }
            }
            // Set: whole units, or a length the guest makes up.
            _ => {
                let (place, flag) = (input.byte(), input.byte());
                let flag = u32::from(flag & 0x3F) | if flag & 0x40 != 0 { PAG_DEFAULT } else { 0 }
                    | if flag & 0x80 != 0 && place & 1 != 0 { 0x40 } else { 0 };
                let made_up = (op & 0x80 != 0).then(|| input.wide());
                let Some(block) = model.get_mut(&base) else {
                    let cb = at(made_up.unwrap_or(1)).unwrap_or(A::from_u32(1));
                    assert!(map.set_spans(at(base + within).unwrap(), cb, flag).is_none(), "nobody's memory");
                    continue;
                };
                let units = block.states.len();
                let first = usize::from(place & 0xF) % units;
                let last = first + usize::from(place >> 4) % (units - first);
                let start = base + first as u64 * block.unit * PAGE;
                let within = within % PAGE;
                let addr = start + within;
                // The last byte asked about lies in unit `last`'s last page.
                let whole = (last + 1 - first) as u64 * block.unit * PAGE - within;
                let cb = match made_up {
                    // Up to the block's end it would name part of a unit.
                    Some(v) if v != 0 && v <= base + block.bytes() - addr => continue,
                    Some(v) => v,
                    None => whole - u64::from(op >> 4) % (PAGE - within),
                };
                let Some(cb_a) = at(cb) else { continue };
                let range = made_up.is_none().then_some(first..last + 1);
                assert_eq!(map.holds(at(addr).unwrap(), cb_a), range.is_some());
                let expected = new_state(block, range, cb, flag);
                let got = map.set_spans(at(addr).unwrap(), cb_a, flag).expect("inside the block");
                match (expected, got) {
                    (Err(e), got) => assert_eq!(got.err(), Some(e)),
                    (Ok(_), Err(e)) => panic!("refused with {e}"),
                    (Ok(state), Ok(out)) => {
                        let (mut changed, mut downgrade, mut fresh, mut gone) = (0, false, 0, 0);
                        for s in &mut block.states[first..=last] {
                            let (old, new) = (rights(*s), rights(state));
                            if old != new { changed += block.unit; }
                            downgrade |= old.0 && !new.0 || old.1 && !new.1 || old.2 && !new.2;
                            if *s & PAG_COMMIT == 0 && state != 0 { fresh += block.unit; }
                            if *s & PAG_COMMIT != 0 && state == 0 { gone += block.unit; }
                            *s = state;
                        }
                        let end = base + (last as u64 + 1) * block.unit * PAGE;
                        let inside = |first: A, n: usize| first.wide() >= start && first.wide() + n as u64 * PAGE <= end;
                        assert!(out.changes.iter().all(|&(a, n, to)| inside(a, n) && rights_of(to) == rights(state)));
                        assert!(out.committed.iter().chain(&out.decommitted).all(|&(a, n)| inside(a, n)));
                        assert_eq!(out.changes.iter().map(|c| c.1 as u64).sum::<u64>(), changed, "every page whose entry changes");
                        assert_eq!((out.committed_count() as u64, out.decommitted_count() as u64), (fresh, gone));
                        assert_eq!(out.downgrade, downgrade, "TLBs flushed when a right goes");
                    }
                }
            }
        }
        if let Some(block) = model.get(&base) { check_block(&map, base, block, within); }
        assert_eq!(map.committed_total() as u64, model.values().map(|b| b.count(|s| s & PAG_COMMIT != 0)).sum::<u64>());
        assert_eq!(map.runs_total(), model.values().map(Block::runs).sum::<usize>(), "equal neighbours are one run");
    }
    // Every block as the model has it, whatever was done to the others.
    for (&base, block) in &model { check_block(&map, base, block, 0); }
    assert!(map.spans().map(|(a, n)| (a.wide(), n)).eq(model.iter().map(|(&b, m)| (b, m.bytes()))));
}

fuzz_target!(|data: &[u8]| {
    let Some((&width, rest)) = data.split_first() else { return };
    if width % 2 == 0 { run::<u32>(&NARROW, Input(rest)) } else { run::<u64>(&WIDE, Input(rest)) }
});
