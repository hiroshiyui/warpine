// SPDX-License-Identifier: GPL-3.0-or-later
//
//! 16-bit segments (ADR-0134): `DosAllocSeg`, `DosReallocSeg`,
//! `DosFreeSeg`, `DosAllocHuge`, `DosReallocHuge`, `DosSizeSeg`,
//! `DosLockSeg`, `DosUnlockSeg` (16-bit DOSCALLS 34, 38, 39, 40, 42, 126,
//! 122, 123).
//!
//! Behaviour from EDM/2's 16-bit API pages:
//! - `DosAllocSeg(Size, pSel, Flags)`: a data segment of `Size` bytes (0:
//!   65536); `Flags` bits 0–3 (giveable, gettable, discardable,
//!   shrinkable when shared), bits 4–15 must be 0 (`ERROR_INVALID_PARAMETER`);
//!   `ERROR_NOT_ENOUGH_MEMORY`.
//! - `DosReallocSeg(Size, Sel)`: a new size (0: 65536); a shared segment
//!   shrinks only with flag bit 3 (`ERROR_ACCESS_DENIED`).
//! - `DosFreeSeg(Sel)`: frees a segment, a huge block whole by its first
//!   selector (`ERROR_ACCESS_DENIED` for anything else).
//! - `DosAllocHuge(NumSeg, Size, pSel, MaxNumSeg, Flags)`: `NumSeg` 64 KB
//!   segments and a last one of `Size` bytes (0: none), selectors
//!   `1 << DosGetHugeShift` (8) apart; `MaxNumSeg` the most 64 KB segments
//!   `DosReallocHuge` may grow it to (0: no growth).
//! - `DosSizeSeg(Sel, pSize)`: a segment's size, or a huge block's
//!   `(NumSeg << 16) + Size`.
//! - `DosLockSeg` / `DosUnlockSeg`: for discardable segments; Warpine never
//!   discards, so they only check the selector.
//!
//! Each segment takes whole 64 KB tiles of the process's memory, from the
//! start of a tile, and its tiles' LDT descriptors (`Loader::set_ldt_tile`)
//! carry its size as limit: `DosReallocSeg` changes the limit. A huge block
//! reserves its tiles together (`MaxNumSeg` + 1 when larger), so it grows
//! in place.
//!
//! Warpine's choices (unverified): a segment always takes a whole tile; a
//! huge block that would grow past what it reserved fails with
//! `ERROR_NOT_ENOUGH_MEMORY`; `DosReallocHuge` with `NumSeg = 0` and `Size = 0`
//! is `ERROR_INVALID_PARAMETER`; the sharing flags are kept but nothing
//! shares the segment yet (`DosGiveSeg` / `DosGetSeg` are not there);
//! `DosLockSeg` / `DosUnlockSeg` of a known segment always succeed.

use std::collections::BTreeMap;

use super::constants::*;
use super::mutex_ext::MutexExt;
use log::debug;

/// `Flags` bits a 16-bit segment allocation may have (bits 0–3).
pub const SEG16_FLAGS: u16 = 0x000F;
/// Flag bit 3: a shared segment may shrink.
const SEG_SIZEABLE: u16 = 0x0008;
/// Flag bit 0: shared through `DosGiveSeg`; bit 1: through `DosGetSeg`.
const SEG_GIVEABLE: u16 = 0x0001;
const SEG_GETTABLE: u16 = 0x0002;
const SEG_SHARED: u16 = SEG_GIVEABLE | SEG_GETTABLE;
/// Most tiles one huge block may reserve (a selector's 13 index bits).
const MAX_HUGE_TILES: u32 = 1024;

/// A 16-bit segment or huge block, by its first tile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seg16 {
    /// Tiles reserved (one for a segment).
    pub reserved: u32,
    /// Full 64 KB segments in use (0 for a segment that is not huge).
    pub full: u32,
    /// Bytes of the last segment (a segment's size, 1–65536).
    pub last: u32,
    pub flags: u16,
    pub huge: bool,
    /// In the session's shared arena (named, giveable or gettable): freed
    /// by letting the arena block go.
    pub shared: bool,
    /// This process's uses of it (`DosGetShrSeg` adds one, `DosFreeSeg`
    /// takes one; at 0 it is freed).
    pub uses: u32,
    /// A data segment of a loaded program or DLL: `DosReallocSeg` grows it,
    /// but `DosFreeSeg` refuses it (code review 2026-12-04: a freed DLL
    /// DGROUP was handed out again and freed a second time at unload).
    pub loaded: bool,
}

impl Seg16 {
    /// Tiles in use.
    pub fn tiles(&self) -> u32 {
        self.full + u32::from(self.last > 0)
    }

    /// `DosSizeSeg`'s answer.
    pub fn size(&self) -> u32 {
        if self.huge { (self.full << 16) + self.last } else { self.last }
    }

    /// Each tile's limit in use: 64 KB − 1 for the full ones, the last
    /// one's size − 1.
    pub fn limits(&self) -> Vec<u16> {
        let mut v = vec![0xFFFF; self.full as usize];
        if self.last > 0 { v.push((self.last - 1) as u16); }
        v
    }
}

/// A process's 16-bit segments, by first tile index.
#[derive(Debug, Default)]
pub struct Seg16Table {
    segs: BTreeMap<u32, Seg16>,
}

impl Seg16Table {
    /// The segment `sel` names, by its first selector.
    pub fn get(&self, sel: u16) -> Option<&Seg16> {
        ldt_flat(sel, 0).and_then(|a| self.segs.get(&(a / TILE_SIZE)))
    }

    pub fn insert(&mut self, tile: u32, seg: Seg16) {
        self.segs.insert(tile, seg);
    }

    pub fn remove(&mut self, sel: u16) -> Option<(u32, Seg16)> {
        let tile = ldt_flat(sel, 0)? / TILE_SIZE;
        self.segs.remove(&tile).map(|s| (tile, s))
    }

    pub fn get_mut(&mut self, sel: u16) -> Option<&mut Seg16> {
        let tile = ldt_flat(sel, 0)? / TILE_SIZE;
        self.segs.get_mut(&tile)
    }
}

/// A 16-bit size argument: 0 means 65536.
fn size16(size: u16) -> u32 {
    if size == 0 { TILE_SIZE } else { u32::from(size) }
}

impl super::Loader {
    /// Point `count` tiles from `base` at the given limits: the ones past
    /// `limits` go back to plain data tiles.
    fn write_seg_tiles(&self, base: u32, count: u32, limits: &[u16]) {
        for i in 0..count {
            let limit = limits.get(i as usize).copied().unwrap_or(0xFFFF);
            self.set_ldt_tile(base + i * TILE_SIZE, limit, false);
        }
    }

    /// Allocate `tiles` zeroed tiles for a segment with `flags`; its first
    /// address, and whether it is in the shared arena: a giveable or
    /// gettable segment is (tile-aligned, so its selector is the same in
    /// every process), others are the process's own memory.
    fn alloc_seg_tiles(&self, tiles: u32, flags: u16) -> Option<(u32, bool)> {
        let bytes = tiles.checked_mul(TILE_SIZE)?;
        if flags & SEG_SHARED != 0 {
            let mut fl = PAG_READ | PAG_WRITE | PAG_COMMIT;
            if flags & SEG_GIVEABLE != 0 { fl |= OBJ_GIVEABLE; }
            if flags & SEG_GETTABLE != 0 { fl |= OBJ_GETTABLE; }
            match self.arena_alloc_at(None, bytes, fl, TILE_SIZE) {
                Some(Ok(addr)) => return Some((addr, true)),
                Some(Err(_)) => return None,
                None => {} // no session: the process's own memory
            }
        }
        let base = self.shared.mem_mgr.lock_or_recover().alloc_tile_aligned(bytes)?;
        // Memory reused from a freed block may hold an earlier user's bytes.
        if self.guest_write_bytes(base, &vec![0u8; bytes as usize]).is_none() {
            self.shared.mem_mgr.lock_or_recover().free(base);
            return None;
        }
        Some((base, false))
    }

    /// Give back a segment's memory: its arena hold, or the process's
    /// memory.
    fn free_seg_tiles(&self, base: u32, shared: bool) {
        if shared {
            let _ = self.arena_free(base);
        } else {
            self.shared.mem_mgr.lock_or_recover().free(base);
        }
    }

    /// DosAllocSeg (16-bit DOSCALLS 34).
    pub fn dos_alloc_seg16(&self, size: u16, p_sel: u32, flags: u16) -> u32 {
        if flags & !SEG16_FLAGS != 0 || p_sel == 0 { return ERROR_INVALID_PARAMETER; }
        let Some((base, shared)) = self.alloc_seg_tiles(1, flags) else { return ERROR_NOT_ENOUGH_MEMORY };
        let seg = Seg16 { reserved: 1, full: 0, last: size16(size), flags, huge: false, shared, uses: 1, loaded: false };
        self.write_seg_tiles(base, 1, &seg.limits());
        let sel = ldt_selector(base);
        if self.guest_write::<u16>(p_sel, sel).is_none() {
            self.write_seg_tiles(base, 1, &[]);
            self.free_seg_tiles(base, shared);
            return ERROR_INVALID_PARAMETER;
        }
        self.shared.seg16.lock_or_recover().insert(base / TILE_SIZE, seg);
        debug!("  DosAllocSeg({}) -> sel {:#06x} at {:#x}", size16(size), sel, base);
        NO_ERROR
    }

    /// DosAllocHuge (16-bit DOSCALLS 40).
    pub fn dos_alloc_huge16(&self, num_seg: u16, size: u16, p_sel: u32, max_num_seg: u16, flags: u16) -> u32 {
        if flags & !SEG16_FLAGS != 0 || p_sel == 0 || (num_seg == 0 && size == 0) {
            return ERROR_INVALID_PARAMETER;
        }
        let (full, last) = (u32::from(num_seg), u32::from(size));
        let in_use = full + u32::from(last > 0);
        // Room to grow to MaxNumSeg full segments and a partial one.
        let reserved = in_use.max(if max_num_seg > 0 { u32::from(max_num_seg) + 1 } else { 0 });
        if reserved > MAX_HUGE_TILES { return ERROR_NOT_ENOUGH_MEMORY; }
        let Some((base, shared)) = self.alloc_seg_tiles(reserved, flags) else { return ERROR_NOT_ENOUGH_MEMORY };
        let seg = Seg16 { reserved, full, last, flags, huge: true, shared, uses: 1, loaded: false };
        self.write_seg_tiles(base, reserved, &seg.limits());
        let sel = ldt_selector(base);
        if self.guest_write::<u16>(p_sel, sel).is_none() {
            self.write_seg_tiles(base, reserved, &[]);
            self.free_seg_tiles(base, shared);
            return ERROR_INVALID_PARAMETER;
        }
        self.shared.seg16.lock_or_recover().insert(base / TILE_SIZE, seg);
        debug!("  DosAllocHuge({} x 64K + {}) -> sel {:#06x}, {} tiles", full, last, sel, reserved);
        NO_ERROR
    }

    /// DosReallocSeg (16-bit DOSCALLS 38).
    pub fn dos_realloc_seg16(&self, size: u16, sel: u16) -> u32 {
        let mut table = self.shared.seg16.lock_or_recover();
        let Some(seg) = table.get_mut(sel).filter(|s| !s.huge) else { return ERROR_ACCESS_DENIED };
        let new = size16(size);
        if new < seg.last && seg.flags & SEG_SHARED != 0 && seg.flags & SEG_SIZEABLE == 0 {
            return ERROR_ACCESS_DENIED;
        }
        seg.last = new;
        let limits = seg.limits();
        drop(table);
        self.write_seg_tiles(ldt_flat(sel, 0).unwrap_or(0), 1, &limits);
        NO_ERROR
    }

    /// DosReallocHuge (16-bit DOSCALLS 42).
    pub fn dos_realloc_huge16(&self, num_seg: u16, size: u16, sel: u16) -> u32 {
        if num_seg == 0 && size == 0 { return ERROR_INVALID_PARAMETER; }
        let mut table = self.shared.seg16.lock_or_recover();
        let Some(seg) = table.get_mut(sel).filter(|s| s.huge) else { return ERROR_INVALID_PARAMETER };
        let (full, last) = (u32::from(num_seg), u32::from(size));
        let in_use = full + u32::from(last > 0);
        if in_use > seg.reserved { return ERROR_NOT_ENOUGH_MEMORY; }
        let shrinks = (full << 16) + last < seg.size();
        if shrinks && seg.flags & SEG_SHARED != 0 && seg.flags & SEG_SIZEABLE == 0 {
            return ERROR_ACCESS_DENIED;
        }
        seg.full = full;
        seg.last = last;
        let (reserved, limits) = (seg.reserved, seg.limits());
        drop(table);
        self.write_seg_tiles(ldt_flat(sel, 0).unwrap_or(0), reserved, &limits);
        NO_ERROR
    }

    /// DosFreeSeg (16-bit DOSCALLS 39): a segment, or a huge block whole.
    pub fn dos_free_seg16(&self, sel: u16) -> u32 {
        {
            let mut table = self.shared.seg16.lock_or_recover();
            match table.get_mut(sel) {
                None => return ERROR_ACCESS_DENIED,
                Some(s) if s.loaded => return ERROR_ACCESS_DENIED,
                Some(s) if s.uses > 1 => { s.uses -= 1; return NO_ERROR; }
                Some(_) => {}
            }
        }
        let Some((tile, seg)) = self.shared.seg16.lock_or_recover().remove(sel) else { return ERROR_ACCESS_DENIED };
        let base = tile * TILE_SIZE;
        self.write_seg_tiles(base, seg.reserved, &[]);
        self.free_seg_tiles(base, seg.shared);
        NO_ERROR
    }

    /// DosAllocShrSeg(Size, pszName, pSel) — 16-bit DOSCALLS 35: a named
    /// segment in the shared arena (`\SHAREMEM\` names), its selector the
    /// same in every process.
    pub fn dos_alloc_shr_seg16(&self, size: u16, p_name: u32, p_sel: u32) -> u32 {
        let Some(name) = super::shared_arena::canonical_name(&self.read_guest_string(p_name)) else { return ERROR_INVALID_NAME };
        if p_sel == 0 { return ERROR_INVALID_PARAMETER; }
        let fl = PAG_READ | PAG_WRITE | PAG_COMMIT;
        let base = match self.arena_alloc_at(Some(name), TILE_SIZE, fl, TILE_SIZE) {
            Some(Ok(addr)) => addr,
            Some(Err(e)) => return e,
            None => return ERROR_NOT_ENOUGH_MEMORY, // no session: nothing to share with
        };
        let seg = Seg16 { reserved: 1, full: 0, last: size16(size), flags: 0, huge: false, shared: true, uses: 1, loaded: false };
        self.write_seg_tiles(base, 1, &seg.limits());
        self.shared.seg16.lock_or_recover().insert(base / TILE_SIZE, seg);
        self.put_sel(p_sel, ldt_selector(base))
    }

    /// DosGetShrSeg(pszName, pSel) — 16-bit DOSCALLS 36: the named segment,
    /// its usage counted (`DosFreeSeg` lets it go).
    pub fn dos_get_shr_seg16(&self, p_name: u32, p_sel: u32) -> u32 {
        let Some(name) = super::shared_arena::canonical_name(&self.read_guest_string(p_name)) else { return ERROR_INVALID_NAME };
        let base = match self.arena_get_named_at(&name, PAG_READ | PAG_WRITE) {
            Some(Ok(addr)) => addr,
            Some(Err(e)) => return e,
            None => return ERROR_FILE_NOT_FOUND,
        };
        // A block 32-bit code allocated without OBJ_TILE has no tiled
        // selector of its own (Warpine's choice: refused).
        if !base.is_multiple_of(TILE_SIZE) {
            let _ = self.arena_free(base);
            return ERROR_ACCESS_DENIED;
        }
        self.adopt_shared_seg(base);
        self.put_sel(p_sel, ldt_selector(base))
    }

    /// DosGiveSeg(Sel, Pid, pRecipientSel) — 16-bit DOSCALLS 37: process
    /// `pid` may use the giveable segment too; its selector is the same
    /// (unverified).
    pub fn dos_give_seg16(&self, sel: u16, pid: u16, p_recipient: u32) -> u32 {
        let giveable = self.shared.seg16.lock_or_recover().get(sel).is_some_and(|s| s.shared && s.flags & SEG_GIVEABLE != 0);
        let Some(base) = ldt_flat(sel, 0).filter(|_| giveable) else { return ERROR_ACCESS_DENIED };
        match self.arena_give(base, u32::from(pid), PAG_READ | PAG_WRITE) {
            Some(NO_ERROR) => self.put_sel(p_recipient, sel),
            Some(ERROR_INVALID_PROCID) => ERROR_INVALID_PROCID,
            _ => ERROR_ACCESS_DENIED,
        }
    }

    /// DosGetSeg(Sel) — 16-bit DOSCALLS 121: access to a gettable segment
    /// another process allocated and passed the selector of.
    pub fn dos_get_seg16(&self, sel: u16) -> u32 {
        let Some(base) = ldt_flat(sel, 0) else { return ERROR_ACCESS_DENIED };
        match self.arena_get(base, PAG_READ | PAG_WRITE) {
            Some(NO_ERROR) => { self.adopt_shared_seg(base); NO_ERROR }
            _ => ERROR_ACCESS_DENIED,
        }
    }

    /// Record a shared segment this process got (`DosGetShrSeg`,
    /// `DosGetSeg`): its tile reaches the whole 64 KB (the size is the
    /// owner's to know), and `DosFreeSeg` lets it go.
    fn adopt_shared_seg(&self, base: u32) {
        // Got again: one more use of the one it has.
        if let Some(s) = self.shared.seg16.lock_or_recover().get_mut(ldt_selector(base)) {
            s.uses += 1;
            return;
        }
        let seg = Seg16 { reserved: 1, full: 0, last: TILE_SIZE, flags: 0, huge: false, shared: true, uses: 1, loaded: false };
        self.write_seg_tiles(base, 1, &seg.limits());
        self.shared.seg16.lock_or_recover().insert(base / TILE_SIZE, seg);
    }

    fn put_sel(&self, p: u32, sel: u16) -> u32 {
        if p == 0 || self.guest_write::<u16>(p, sel).is_none() { ERROR_INVALID_PARAMETER } else { NO_ERROR }
    }

    /// DosSizeSeg (16-bit DOSCALLS 126).
    pub fn dos_size_seg16(&self, sel: u16, p_size: u32) -> u32 {
        let Some(size) = self.shared.seg16.lock_or_recover().get(sel).map(Seg16::size) else {
            return ERROR_ACCESS_DENIED;
        };
        if p_size == 0 || self.guest_write::<u32>(p_size, size).is_none() { ERROR_INVALID_PARAMETER } else { NO_ERROR }
    }

    /// DosLockSeg / DosUnlockSeg (16-bit DOSCALLS 122 / 123): Warpine never
    /// discards a segment, so they only check that `sel` is one.
    pub fn dos_lock_seg16(&self, sel: u16) -> u32 {
        if self.shared.seg16.lock_or_recover().get(sel).is_some() { NO_ERROR } else { ERROR_ACCESS_DENIED }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Loader;

    fn sel_at(l: &Loader, p: u32) -> u16 { l.guest_read::<u16>(p).unwrap() }

    /// A segment is a tile of its own whose descriptor carries its size;
    /// realloc changes the limit, free gives the tile back.
    #[test]
    fn segments_are_tiles_sized_by_their_descriptor() {
        let l = Loader::new_mock();
        l.setup_idt();
        let p = 0x3000;
        assert_eq!(l.dos_alloc_seg16(100, p, 0x10), ERROR_INVALID_PARAMETER, "reserved flag bits");
        assert_eq!(l.dos_alloc_seg16(100, p, 0), NO_ERROR);
        let sel = sel_at(&l, p);
        assert_eq!(sel & 7, 7, "an LDT selector at RPL 3");
        let base = ldt_flat(sel, 0).unwrap();
        assert!(base.is_multiple_of(TILE_SIZE));
        assert_eq!(l.gdt_segment(sel).unwrap().limit, 99);
        let size = 0x3100;
        assert_eq!(l.dos_size_seg16(sel, size), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(size), Some(100));
        assert_eq!(l.dos_realloc_seg16(0, sel), NO_ERROR, "0 is 65536");
        assert_eq!(l.gdt_segment(sel).unwrap().limit, 0xFFFF);
        assert_eq!(l.dos_lock_seg16(sel), NO_ERROR);
        assert_eq!(l.dos_free_seg16(sel), NO_ERROR);
        assert_eq!(l.dos_free_seg16(sel), ERROR_ACCESS_DENIED, "twice");
        assert_eq!(l.dos_lock_seg16(sel), ERROR_ACCESS_DENIED);
        assert_eq!(l.dos_size_seg16(sel, size), ERROR_ACCESS_DENIED);
        assert_eq!(l.dos_realloc_seg16(10, 0x0007), ERROR_ACCESS_DENIED, "not a segment");
    }

    /// Code review 2026-12-04: a loaded module's data segment grows with
    /// DosReallocSeg but DosFreeSeg refuses it.
    #[test]
    fn a_loaded_data_segment_cannot_be_freed() {
        let l = Loader::new_mock();
        l.setup_idt();
        let base = 0x0050_0000;
        l.set_ne_descriptors(&[(base, 0xFF, false)]);
        let sel = ldt_selector(base);
        assert_eq!(l.dos_free_seg16(sel), ERROR_ACCESS_DENIED);
        assert_eq!(l.dos_realloc_seg16(0x200, sel), NO_ERROR, "it still grows");
        assert_eq!(l.gdt_segment(sel).unwrap().limit, 0x1FF);
    }

    /// A shared segment shrinks only with the sizeable flag.
    #[test]
    fn shared_segments_shrink_only_when_sizeable() {
        let l = Loader::new_mock();
        l.setup_idt();
        assert_eq!(l.dos_alloc_seg16(1000, 0x3000, 0x0001), NO_ERROR);
        let sel = sel_at(&l, 0x3000);
        assert_eq!(l.dos_realloc_seg16(500, sel), ERROR_ACCESS_DENIED);
        assert_eq!(l.dos_realloc_seg16(2000, sel), NO_ERROR, "it may grow");
        assert_eq!(l.dos_alloc_seg16(1000, 0x3000, 0x0009), NO_ERROR);
        assert_eq!(l.dos_realloc_seg16(500, sel_at(&l, 0x3000)), NO_ERROR);
    }

    /// A huge block: selectors 8 apart, full tiles then the partial one,
    /// growth up to MaxNumSeg, one DosFreeSeg for all of it.
    #[test]
    fn huge_blocks_are_consecutive_tiles() {
        let l = Loader::new_mock();
        l.setup_idt();
        assert_eq!(l.dos_alloc_huge16(0, 0, 0x3000, 0, 0), ERROR_INVALID_PARAMETER);
        assert_eq!(l.dos_alloc_huge16(2, 0x100, 0x3000, 4, 0), NO_ERROR);
        let sel = sel_at(&l, 0x3000);
        let step = 1u16 << HUGE_SHIFT_16;
        assert_eq!(l.gdt_segment(sel).unwrap().limit, 0xFFFF);
        assert_eq!(l.gdt_segment(sel + step).unwrap().limit, 0xFFFF);
        assert_eq!(l.gdt_segment(sel + 2 * step).unwrap().limit, 0xFF);
        assert_eq!(ldt_flat(sel + step, 0), ldt_flat(sel, 0).map(|a| a + TILE_SIZE));
        assert_eq!(l.dos_size_seg16(sel, 0x3100), NO_ERROR);
        assert_eq!(l.guest_read::<u32>(0x3100), Some(0x2_0100));
        assert_eq!(l.dos_realloc_huge16(4, 0x10, sel), NO_ERROR, "up to MaxNumSeg");
        assert_eq!(l.gdt_segment(sel + 4 * step).unwrap().limit, 0xF);
        assert_eq!(l.dos_realloc_huge16(5, 0x10, sel), ERROR_NOT_ENOUGH_MEMORY, "past what it reserved");
        assert_eq!(l.dos_realloc_huge16(1, 0, sel), NO_ERROR, "it may shrink");
        assert_eq!(l.dos_realloc_seg16(10, sel), ERROR_ACCESS_DENIED, "not with DosReallocSeg");
        assert_eq!(l.dos_free_seg16(sel + step), ERROR_ACCESS_DENIED, "only by its first selector");
        assert_eq!(l.dos_free_seg16(sel), NO_ERROR);
        assert_eq!(l.dos_realloc_huge16(1, 0, sel), ERROR_INVALID_PARAMETER);
    }
}
