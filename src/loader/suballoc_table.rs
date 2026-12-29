// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The bookkeeping of suballocation pools (`suballoc.rs`): pools by base
//! address, their free ranges and attaches, and the session's shared table
//! as text (`SubAllocTable::encode` / `parse`; the table file is written
//! by the session's processes, so `parse` checks everything and is fuzzed,
//! `fuzz/fuzz_targets/suballoc_table.rs`). No I/O, no guest memory.

use std::collections::{BTreeMap, HashSet};

use super::constants::*;

/// Bytes of control information at the start of every pool.
pub const DOSSUB_CONTROL_SIZE: u32 = 64;
/// Allocation granularity.
pub const DOSSUB_GRANULE: u32 = 8;
/// Smallest pool: the control information plus one granule.
pub const DOSSUB_MIN_POOL: u32 = DOSSUB_CONTROL_SIZE + DOSSUB_GRANULE;
/// Most pools a process has at once.
pub const MAX_SUBALLOC_POOLS: usize = 1024;
/// Most separate free ranges in one pool (a guest cannot make the host
/// bookkeeping grow without bound by fragmenting a large pool).
pub const MAX_FREE_RANGES: usize = 65536;
/// The flags a pool keeps, which a request to make it larger repeats.
const KIND_FLAGS: u32 = DOSSUB_SPARSE_OBJ | DOSSUB_SERIALIZE;
pub const VALID_FLAGS: u32 = DOSSUB_INIT | DOSSUB_GROW | DOSSUB_SPARSE_OBJ | DOSSUB_SERIALIZE;
/// Most shared pools in a session.
pub const MAX_SHARED_POOLS: usize = 256;
/// Most separate free ranges in one shared pool.
pub const MAX_SHARED_FREE_RANGES: usize = 1024;
/// Most processes attached to one shared pool.
pub const MAX_SHARED_ATTACHERS: usize = 256;
/// The shared table's first line.
const SHARED_HEADER: &str = "warpine-suballoc 1";
/// Largest shared table: a header, then per pool its numbers, attaches and
/// free ranges (at most 21 bytes each, decimal `u32:u32,`).
pub const MAX_SHARED_TABLE_BYTES: usize = 32
    + MAX_SHARED_POOLS * (40 + (MAX_SHARED_ATTACHERS + MAX_SHARED_FREE_RANGES) * 22);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Pool {
    size: u32,
    /// Its `DOSSUB_SPARSE_OBJ` and `DOSSUB_SERIALIZE` ([`KIND_FLAGS`]).
    kind: u32,
    /// `DosSubSetMem` calls not yet matched by `DosSubUnsetMem`, by OS/2
    /// process id (a private table uses the caller's).
    attaches: BTreeMap<u32, u32>,
    /// Free ranges: start address → length (merged, non-adjacent).
    free: BTreeMap<u32, u32>,
}

impl Pool {
    fn largest_block(&self) -> u32 {
        self.size - DOSSUB_CONTROL_SIZE
    }
}

/// `size` rounded up to the granule; `None` on overflow.
fn round_up(size: u32) -> Option<u32> {
    size.checked_next_multiple_of(DOSSUB_GRANULE)
}

/// Suballocation pools by base address (pure bookkeeping): the process's
/// own, or the session's shared ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubAllocTable {
    pools: BTreeMap<u32, Pool>,
    max_pools: usize,
    max_free: usize,
    max_attachers: usize,
}

impl Default for SubAllocTable {
    fn default() -> Self {
        SubAllocTable { pools: BTreeMap::new(), max_pools: MAX_SUBALLOC_POOLS, max_free: MAX_FREE_RANGES, max_attachers: usize::MAX }
    }
}

impl SubAllocTable {
    /// An empty table with the shared pools' bounds.
    pub fn shared() -> Self {
        SubAllocTable { pools: BTreeMap::new(), max_pools: MAX_SHARED_POOLS, max_free: MAX_SHARED_FREE_RANGES,
            max_attachers: MAX_SHARED_ATTACHERS }
    }

    /// Whether `[start, end)` overlaps a pool other than the one at `except`.
    fn overlaps_pool(&self, start: u32, end: u32, except: Option<u32>) -> bool {
        self.pools.iter().any(|(&b, p)| Some(b) != except && b < end && start < b + p.size)
    }

    /// `DosSubSetMem` by process `me`; `mem_size` bounds the pool (guest
    /// memory size).
    pub fn set(&mut self, me: u32, base: u32, flags: u32, size: u32, mem_size: u32) -> u32 {
        if flags & !VALID_FLAGS != 0 {
            return ERROR_DOSSUB_BADFLAG;
        }
        let size = size & !(DOSSUB_GRANULE - 1);
        let kind = flags & KIND_FLAGS;
        if flags & DOSSUB_GROW != 0 {
            return self.grow(base, size, kind, mem_size);
        }
        if flags & DOSSUB_INIT == 0 {
            // Attach to a pool set up before.
            let max_attachers = self.max_attachers;
            return match self.pools.get_mut(&base) {
                Some(p) if !p.attaches.contains_key(&me) && p.attaches.len() >= max_attachers => ERROR_NOT_ENOUGH_MEMORY,
                Some(p) => {
                    let n = p.attaches.entry(me).or_insert(0);
                    *n = n.saturating_add(1);
                    NO_ERROR
                }
                None => ERROR_INVALID_PARAMETER,
            };
        }
        if base == 0 || size < DOSSUB_MIN_POOL {
            return ERROR_INVALID_PARAMETER;
        }
        let Some(end) = base.checked_add(size).filter(|&e| e <= mem_size) else {
            return ERROR_INVALID_PARAMETER;
        };
        if self.overlaps_pool(base, end, None) {
            return ERROR_DOSSUB_OVERLAP;
        }
        if self.pools.len() >= self.max_pools {
            return ERROR_NOT_ENOUGH_MEMORY;
        }
        let usable = base.wrapping_add(DOSSUB_CONTROL_SIZE);
        self.pools.insert(base, Pool {
            size, kind, attaches: BTreeMap::from([(me, 1)]),
            free: BTreeMap::from([(usable, end - usable)]),
        });
        NO_ERROR
    }

    fn grow(&mut self, base: u32, size: u32, kind: u32, mem_size: u32) -> u32 {
        let Some(pool) = self.pools.get(&base) else { return ERROR_INVALID_PARAMETER };
        if pool.kind != kind {
            return ERROR_DOSSUB_BADFLAG;
        }
        if size < pool.size {
            return ERROR_DOSSUB_SHRINK;
        }
        let old_end = base + pool.size;
        let Some(end) = base.checked_add(size).filter(|&e| e <= mem_size) else {
            return ERROR_INVALID_PARAMETER;
        };
        if self.overlaps_pool(base, end, Some(base)) {
            return ERROR_DOSSUB_OVERLAP;
        }
        let pool = self.pools.get_mut(&base).expect("pool looked up above");
        pool.size = size;
        if end > old_end {
            insert_free(&mut pool.free, old_end, end - old_end);
        }
        NO_ERROR
    }

    /// Whether the pool at `base` commits its pages as it gives them out.
    pub fn is_sparse(&self, base: u32) -> bool {
        self.pools.get(&base).is_some_and(|p| p.kind & DOSSUB_SPARSE_OBJ != 0)
    }

    /// `DosSubAllocMem`: the address of a new block.
    pub fn alloc(&mut self, base: u32, size: u32) -> Result<u32, u32> {
        let pool = self.pools.get_mut(&base).ok_or(ERROR_DOSSUB_CORRUPTED)?;
        if size == 0 {
            return Err(ERROR_INVALID_PARAMETER);
        }
        let size = round_up(size).filter(|&s| s <= pool.largest_block()).ok_or(ERROR_DOSSUB_BADSIZE)?;
        let (&start, &len) = pool.free.iter().find(|&(_, &len)| len >= size).ok_or(ERROR_DOSSUB_NOMEM)?;
        pool.free.remove(&start);
        if len > size {
            pool.free.insert(start + size, len - size);
        }
        Ok(start)
    }

    /// `DosSubFreeMem`.
    pub fn free(&mut self, base: u32, block: u32, size: u32) -> u32 {
        let Some(pool) = self.pools.get_mut(&base) else { return ERROR_DOSSUB_CORRUPTED };
        if size == 0 {
            return ERROR_INVALID_PARAMETER;
        }
        let Some(size) = round_up(size).filter(|&s| s <= pool.largest_block()) else {
            return ERROR_DOSSUB_BADSIZE;
        };
        let usable = base.wrapping_add(DOSSUB_CONTROL_SIZE);
        let pool_end = base + pool.size;
        let inside = block >= usable && (block - usable).is_multiple_of(DOSSUB_GRANULE)
            && block.checked_add(size).is_some_and(|e| e <= pool_end);
        if !inside {
            return ERROR_INVALID_PARAMETER;
        }
        let end = block + size;
        // The free range starting at or before the block, and the next one.
        let before = pool.free.range(..=block).next_back().map(|(&s, &l)| (s, l));
        let after = pool.free.range(block..).next().map(|(&s, &l)| (s, l));
        if before.is_some_and(|(s, l)| s + l > block) || after.is_some_and(|(s, _)| s < end) {
            return ERROR_DOSSUB_OVERLAP;
        }
        let joins = before.is_some_and(|(s, l)| s + l == block) || after.is_some_and(|(s, _)| s == end);
        if !joins && pool.free.len() >= self.max_free {
            return ERROR_NOT_ENOUGH_MEMORY;
        }
        insert_free(&mut pool.free, block, size);
        NO_ERROR
    }

    /// `DosSubUnsetMem` by process `me` (one that never attached ends
    /// nothing: `ERROR_DOSSUB_CORRUPTED`, as for no pool).
    pub fn unset(&mut self, me: u32, base: u32) -> u32 {
        let Some(pool) = self.pools.get_mut(&base) else { return ERROR_DOSSUB_CORRUPTED };
        let Some(n) = pool.attaches.get_mut(&me) else { return ERROR_DOSSUB_CORRUPTED };
        *n -= 1;
        if *n == 0 { pool.attaches.remove(&me); }
        if pool.attaches.is_empty() {
            self.pools.remove(&base);
        }
        NO_ERROR
    }

    /// Drop the attaches of processes not in `live`, then pools left with
    /// none or whose memory `keep(base, size)` no longer allows.
    pub fn sweep(&mut self, live: &HashSet<u32>, keep: impl Fn(u32, u32) -> bool) {
        self.pools.retain(|&b, p| {
            p.attaches.retain(|pid, _| live.contains(pid));
            !p.attaches.is_empty() && keep(b, p.size)
        });
    }

    /// The shared table as text: a header line, then a line per pool:
    /// `base size kind pid:count,… start:len,…` (decimal).
    pub fn encode(&self) -> String {
        let mut s = format!("{SHARED_HEADER}\n");
        for (b, p) in &self.pools {
            let attaches: Vec<String> = p.attaches.iter().map(|(pid, n)| format!("{pid}:{n}")).collect();
            let free: Vec<String> = p.free.iter().map(|(s, l)| format!("{s}:{l}")).collect();
            let free = if free.is_empty() { "-".to_string() } else { free.join(",") };
            s.push_str(&format!("{b} {} {} {} {free}\n", p.size, p.kind, attaches.join(",")));
        }
        s
    }

    /// A shared table read back (`None`: malformed, wholly). Every pool is
    /// checked: inside `[lo, hi)`, at least the smallest size, on the
    /// 8-byte grid, not overlapping another; attaches non-zero and bounded;
    /// free ranges sorted, apart, on the grid and inside the usable space.
    pub fn parse(bytes: &[u8], lo: u32, hi: u32) -> Option<SubAllocTable> {
        let text = std::str::from_utf8(bytes).ok()?;
        let mut lines = text.lines();
        if lines.next()? != SHARED_HEADER { return None; }
        let mut t = SubAllocTable::shared();
        let pair = |s: &str| -> Option<(u32, u32)> {
            let (a, b) = s.split_once(':')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        };
        let mut last_end = lo;
        for line in lines {
            let f: Vec<&str> = line.split(' ').collect();
            let [b, size, kind, attaches, free] = f[..] else { return None };
            let (base, size): (u32, u32) = (b.parse().ok()?, size.parse().ok()?);
            let end = base.checked_add(size)?;
            if t.pools.len() >= MAX_SHARED_POOLS || base < last_end || end > hi || size < DOSSUB_MIN_POOL
                || !size.is_multiple_of(DOSSUB_GRANULE) {
                return None;
            }
            last_end = end;
            let kind = kind.parse::<u32>().ok().filter(|k| k & !KIND_FLAGS == 0)?;
            let mut att = BTreeMap::new();
            for a in attaches.split(',') {
                let (pid, n) = pair(a)?;
                if n == 0 || att.insert(pid, n).is_some() || att.len() > MAX_SHARED_ATTACHERS { return None; }
            }
            let mut free_map = BTreeMap::new();
            let mut next = base.wrapping_add(DOSSUB_CONTROL_SIZE);
            if free != "-" {
                for r in free.split(',') {
                    let (s, l) = pair(r)?;
                    let e = s.checked_add(l)?;
                    // Sorted and apart (merged ranges never touch).
                    let apart = if free_map.is_empty() { s >= next } else { s > next };
                    if l == 0 || !apart || e > end || !(s - base).is_multiple_of(DOSSUB_GRANULE)
                        || !l.is_multiple_of(DOSSUB_GRANULE) || free_map.len() >= MAX_SHARED_FREE_RANGES {
                        return None;
                    }
                    free_map.insert(s, l);
                    next = e;
                }
            }
            t.pools.insert(base, Pool { size, kind, attaches: att, free: free_map });
        }
        Some(t)
    }

    /// `DosFreeMem` freed `[start, start + len)`: pools that overlap it end,
    /// whatever their attach count, so a new pool may be set up there (the
    /// reference asks for `DosSubUnsetMem` first; a program that skips it
    /// would otherwise leave a stale pool behind). How many ended.
    pub fn forget_range(&mut self, start: u32, len: u32) -> usize {
        let end = start.saturating_add(len);
        let before = self.pools.len();
        self.pools.retain(|&b, p| !(b < end && start < b.saturating_add(p.size)));
        before - self.pools.len()
    }

    /// The size of the pool at `base`.
    pub fn pool_size(&self, base: u32) -> Option<u32> {
        self.pools.get(&base).map(|p| p.size)
    }

    /// Bytes free in the pool at `base` (tests and tracing).
    pub fn free_bytes(&self, base: u32) -> Option<u32> {
        self.pools.get(&base).map(|p| p.free.values().sum())
    }
}

/// Add free range `[start, start + len)`, which overlaps no free range,
/// merging it with adjacent ones.
fn insert_free(free: &mut BTreeMap<u32, u32>, mut start: u32, mut len: u32) {
    if let Some((&s, &l)) = free.range(..start).next_back() && s + l == start {
        free.remove(&s);
        start = s;
        len += l;
    }
    if let Some(&l) = free.get(&(start + len)) {
        free.remove(&(start + len));
        len += l;
    }
    free.insert(start, len);
}
