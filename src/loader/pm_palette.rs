// SPDX-License-Identifier: GPL-3.0-or-later
//! The palette manager (PMGPI): palettes of RGB entries a program makes
//! (`GpiCreatePalette`), changes (`GpiSetPaletteEntries`,
//! `GpiAnimatePalette`, `GpiResizePalette`), asks about
//! (`GpiQueryPaletteInfo`, `GpiQueryNearestPaletteIndex`) and selects into
//! a presentation space (`GpiSelectPalette` / `GpiQueryPalette`): while one
//! is selected, colour index *i* is the palette's entry *i* (the PM
//! Reference, "Palette Manager"). `WinRealizePalette` has nothing to
//! realize: Warpine's surfaces hold true colour, so no hardware palette
//! changes and no colour is remapped (0 changed).
//!
//! Warpine's choices (unverified, ADR-0191): at most `MAX_PALETTE_ENTRIES`
//! entries a palette and `MAX_PALETTES` palettes a process; an index past
//! a selected palette's end draws in the default colour of that index; an
//! entry's `PC_EXPLICIT` is kept and ignored; `GpiAnimatePalette` counts
//! the animating entries it changed, as if each had a place in the
//! hardware's palette.

use super::guest_ptr::GuestPtr;
use std::collections::HashMap;

use super::constants::{LCOLF_CONSECRGB, LCOLOPT_INDEX, LCOL_PURECOLOR, PMERR_INSUFFICIENT_MEMORY, PMERR_INVALID_PARAMETERS,
    PMERR_INV_COLOR_DATA, PMERR_INV_COLOR_OPTIONS, PMERR_INV_COLOR_START_INDEX, PMERR_INV_HPS, PMERR_INV_LENGTH_OR_COUNT};
use super::mutex_ext::MutexExt;

/// The most entries a palette holds (Warpine's bound).
pub const MAX_PALETTE_ENTRIES: u32 = 4096;
/// The most palettes a process holds (Warpine's bound).
pub const MAX_PALETTES: usize = 256;
/// `PAL_ERROR` (`pmgpi.h`): a palette call's failure value.
pub const PAL_ERROR: u32 = u32::MAX;
/// `PMERR_INV_HPAL` (`pmerr.h`).
pub const PMERR_INV_HPAL: u32 = 0x2111;
/// `PMERR_PALETTE_SELECTED` (`pmerr.h`): a palette still selected in a
/// presentation space cannot be deleted.
pub const PMERR_PALETTE_SELECTED: u32 = 0x210F;
/// `PMERR_NO_PALETTE_SELECTED` (`<pmerr.h>`).
const PMERR_NO_PALETTE_SELECTED: u32 = 0x2110;
/// `PMERR_INV_COLOR_FORMAT` (`pmerr.h`).
pub const PMERR_INV_COLOR_FORMAT: u32 = 0x2055;
/// `LCOL_OVERRIDE_DEFAULT_COLORS` (`pmgpi.h`): use the whole hardware
/// palette.
const LCOL_OVERRIDE_DEFAULT_COLORS: u32 = 8;
/// The flags of an entry (`pmgpi.h`), in its high byte: it animates; it
/// names an entry of the hardware's palette.
const PC_RESERVED: u32 = 1;
const PC_EXPLICIT: u32 = 2;
/// Where the flags stand.
const FLAG_SHIFT: u32 = 24;
/// First palette handle; handles count up from it.
const FIRST_HPAL: u32 = 0x5A00_0001;

/// The process's palettes: handle → entries (`0x00RRGGBB` with the
/// `PC_*` flags in the high byte).
#[derive(Debug, Default)]
pub struct PaletteTable {
    palettes: HashMap<u32, Vec<u32>>,
    next: u32,
}

impl PaletteTable {
    /// A new palette of `entries`: its handle, or `None` past
    /// [`MAX_PALETTES`].
    pub fn create(&mut self, entries: Vec<u32>) -> Option<u32> {
        if self.palettes.len() >= MAX_PALETTES { return None; }
        if self.next < FIRST_HPAL { self.next = FIRST_HPAL; }
        while self.palettes.contains_key(&self.next) || self.next == PAL_ERROR || self.next == 0 {
            self.next = self.next.wrapping_add(1);
        }
        let h = self.next;
        self.next = self.next.wrapping_add(1);
        self.palettes.insert(h, entries);
        Some(h)
    }

    pub fn get(&self, h: u32) -> Option<&Vec<u32>> { self.palettes.get(&h) }
    pub fn get_mut(&mut self, h: u32) -> Option<&mut Vec<u32>> { self.palettes.get_mut(&h) }
    pub fn remove(&mut self, h: u32) -> bool { self.palettes.remove(&h).is_some() }
}

/// The index of the entry of `entries` nearest to `rgb` (the least sum of
/// squared differences; the first of equals).
pub fn nearest_index(entries: &[u32], rgb: u32) -> Option<u32> {
    let parts = |c: u32| [(c >> 16) & 0xFF, (c >> 8) & 0xFF, c & 0xFF].map(|v| v as i32);
    let want = parts(rgb);
    entries.iter().enumerate()
        .min_by_key(|&(i, &e)| {
            let p = parts(e);
            ((p[0] - want[0]).pow(2) + (p[1] - want[1]).pow(2) + (p[2] - want[2]).pow(2), i)
        })
        .map(|(i, _)| i as u32)
}

impl super::Loader {
    /// The palette calls (PMGPI): `None` for another ordinal.
    pub(super) fn handle_palette_call(&self, tid: u32, ordinal: u32, arg: &dyn Fn(u64) -> u32) -> Option<u32> {
        Some(match ordinal {
            594 => {
                // GpiCreatePalette(HAB hab, ULONG flOptions, ULONG ulFormat, ULONG ulCount, PULONG aulTable) → HPAL
                self.gpi_create_palette(arg(8), arg(12), arg(16), arg(20)).unwrap_or_else(|code| self.pm_fail_value(tid, code, 0))
            }
            577 => {
                // GpiDeletePalette(HPAL hpal) → BOOL
                self.gpi_delete_palette(tid, arg(4))
            }
            578 => {
                // GpiSelectPalette(HPS hps, HPAL hpal) → HPAL
                self.gpi_select_palette(tid, arg(4), arg(8))
            }
            579 => {
                // GpiQueryPalette(HPS hps) → HPAL
                let wm = self.shared.window_mgr.lock_or_recover();
                match wm.ps_map.get(&arg(4)) {
                    Some(ps) => ps.palette,
                    None => { drop(wm); self.pm_fail_value(tid, PMERR_INV_HPS, PAL_ERROR) }
                }
            }
            596 => {
                // GpiSetPaletteEntries(HPAL hpal, ULONG ulFormat, ULONG ulStart, ULONG ulCount, PULONG aulTable) → BOOL
                let done = self.gpi_change_palette((arg(4), arg(8)), arg(12), arg(16), arg(20), false);
                done.map_or_else(|code| self.pm_fail_value(tid, code, 0), |_| 1)
            }
            595 => {
                // GpiAnimatePalette(HPAL hpal, ULONG ulFormat, ULONG ulStart, ULONG ulCount, PULONG aulTable) → LONG
                self.gpi_change_palette((arg(4), arg(8)), arg(12), arg(16), arg(20), true)
                    .unwrap_or_else(|code| self.pm_fail_value(tid, code, PAL_ERROR))
            }
            597 => {
                // GpiQueryPaletteInfo(HPAL hpal, HPS hps, ULONG flOptions, ULONG ulStart, ULONG ulCount, PULONG aulArray) → LONG
                self.gpi_query_palette_info((arg(4), arg(8)), arg(12), arg(16), arg(20), arg(24))
                    .unwrap_or_else(|code| self.pm_fail_value(tid, code, PAL_ERROR))
            }
            666 => {
                // GpiResizePalette(HPAL hpal, ULONG newsize) → ULONG
                self.gpi_resize_palette(tid, arg(4), arg(8))
            }
            667 => {
                // GpiQueryNearestPaletteIndex(HPAL hpal, ULONG color) → LONG
                let wm = self.shared.window_mgr.lock_or_recover();
                match wm.palettes.get(arg(4)) {
                    Some(e) => nearest_index(e, arg(8) & 0x00FF_FFFF).unwrap_or(PAL_ERROR),
                    None => { drop(wm); self.pm_fail_value(tid, PMERR_INV_HPAL, PAL_ERROR) }
                }
            }
            _ => return None,
        })
    }

    /// `count` entries of `format` read from `table`: `Err(PMERR_*)` when
    /// they cannot be.
    fn palette_entries(&self, format: u32, count: u32, table: u32) -> Result<Vec<u32>, u32> {
        if format != LCOLF_CONSECRGB { return Err(PMERR_INV_COLOR_FORMAT); }
        if count > MAX_PALETTE_ENTRIES { return Err(PMERR_INV_LENGTH_OR_COUNT); }
        (0..count).map(|i| {
            let entry = self.guest_read::<u32>(table.wrapping_add(4 * i)).ok_or(PMERR_INVALID_PARAMETERS)?;
            if (entry >> FLAG_SHIFT) & !(PC_RESERVED | PC_EXPLICIT) != 0 { Err(PMERR_INV_COLOR_DATA) } else { Ok(entry) }
        }).collect()
    }

    fn gpi_create_palette(&self, options: u32, format: u32, count: u32, table: u32) -> Result<u32, u32> {
        if options & !(LCOL_PURECOLOR | LCOL_OVERRIDE_DEFAULT_COLORS) != 0 { return Err(PMERR_INV_COLOR_OPTIONS); }
        let entries = self.palette_entries(format, count, table)?;
        if entries.is_empty() { return Err(PMERR_INV_LENGTH_OR_COUNT); }
        self.shared.window_mgr.lock_or_recover().palettes.create(entries).ok_or(PMERR_INSUFFICIENT_MEMORY)
    }

    fn gpi_delete_palette(&self, tid: u32, hpal: u32) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let err = if wm.palettes.get(hpal).is_none() {
            PMERR_INV_HPAL
        } else if hpal != 0 && wm.ps_map.values().any(|ps| ps.palette == hpal) {
            PMERR_PALETTE_SELECTED
        } else {
            wm.palettes.remove(hpal);
            return 1;
        };
        drop(wm);
        self.pm_fail_value(tid, err, 0)
    }

    fn gpi_select_palette(&self, tid: u32, hps: u32, hpal: u32) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let colors = if hpal == 0 { Some(Vec::new()) } else { wm.palettes.get(hpal).cloned() };
        let Some(colors) = colors else { drop(wm); return self.pm_fail_value(tid, PMERR_INV_HPAL, PAL_ERROR) };
        let Some(ps) = wm.ps_map.get_mut(&hps) else { drop(wm); return self.pm_fail_value(tid, PMERR_INV_HPS, PAL_ERROR) };
        let old = std::mem::replace(&mut ps.palette, hpal);
        ps.palette_colors = colors;
        old
    }

    /// Entries `start..start + count` of palette `hpal` replaced from
    /// `table`: how many changed. The presentation spaces it is selected in
    /// draw with the new ones. To `animate`, only the entries that are
    /// animating ones there and in the table are.
    fn gpi_change_palette(&self, (hpal, format): (u32, u32), start: u32, count: u32, table: u32, animate: bool) -> Result<u32, u32> {
        let entries = self.palette_entries(format, count, table)?;
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let wm = &mut *wm;
        let pal = wm.palettes.get_mut(hpal).ok_or(PMERR_INV_HPAL)?;
        // "It is an error if a palette is selected into a presentation space
        // that is within an area or path definition".
        for ps in wm.ps_map.values().filter(|ps| ps.palette == hpal) { ps.outside_brackets()?; }
        let rest = pal.get_mut(start as usize..).ok_or(PMERR_INV_COLOR_START_INDEX)?;
        let slot = rest.get_mut(..count as usize).ok_or(PMERR_INV_LENGTH_OR_COUNT)?;
        let mut changed = 0;
        for (old, new) in slot.iter_mut().zip(entries) {
            if *old == new || animate && (*old & new) >> FLAG_SHIFT & PC_RESERVED == 0 { continue; }
            *old = new;
            changed += 1;
        }
        let colors = pal.clone();
        for ps in wm.ps_map.values_mut().filter(|ps| ps.palette == hpal) {
            ps.palette_colors = colors.clone();
        }
        Ok(changed)
    }

    /// GpiQueryPaletteInfo: the entries from `start` on, with their indices
    /// for `LCOLOPT_INDEX`; without a palette the default colours. `count`
    /// 0 asks how many elements there are.
    fn gpi_query_palette_info(&self, (hpal, hps): (u32, u32), options: u32, start: u32, count: u32, array: u32) -> Result<u32, u32> {
        let entries = {
            let wm = self.shared.window_mgr.lock_or_recover();
            if hpal != 0 {
                wm.palettes.get(hpal).cloned().ok_or(PMERR_INV_HPAL)?
            } else if wm.ps_map.contains_key(&hps) {
                use super::pm_types::{default_color, MAX_DEFAULT_COLOR_INDEX};
                (0..=MAX_DEFAULT_COLOR_INDEX).map(default_color).collect()
            } else {
                return Err(PMERR_INV_HPS);
            }
        };
        if options & !LCOLOPT_INDEX != 0 { return Err(PMERR_INV_COLOR_OPTIONS); }
        if (count as i32) < 0 { return Err(PMERR_INV_LENGTH_OR_COUNT); }
        let from = entries.get(start as usize..).ok_or(PMERR_INV_COLOR_START_INDEX)?;
        let elements: Vec<u32> = if options & LCOLOPT_INDEX != 0 {
            (start..).zip(from).flat_map(|(i, &rgb)| [i, rgb]).collect()
        } else {
            from.to_vec()
        };
        if count == 0 { return Ok(elements.len() as u32); }
        // An index comes with its colour.
        let room = if options & LCOLOPT_INDEX != 0 { count & !1 } else { count };
        let n = elements.len().min(room as usize);
        let bytes: Vec<u8> = elements[..n].iter().flat_map(|e| e.to_le_bytes()).collect();
        if n > 0 && (array == 0 || self.guest_write_bytes(array, &bytes).is_none()) { return Err(PMERR_INVALID_PARAMETERS); }
        Ok(n as u32)
    }

    fn gpi_resize_palette(&self, tid: u32, hpal: u32, size: u32) -> u32 {
        if size == 0 || size > MAX_PALETTE_ENTRIES { return self.pm_fail_value(tid, PMERR_INV_LENGTH_OR_COUNT, 0); }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(pal) = wm.palettes.get_mut(hpal) else { drop(wm); return self.pm_fail_value(tid, PMERR_INV_HPAL, 0) };
        pal.resize(size as usize, 0);
        let colors = pal.clone();
        for ps in wm.ps_map.values_mut().filter(|ps| ps.palette == hpal) {
            ps.palette_colors = colors.clone();
        }
        1
    }

    /// `WinRealizePalette(hwnd, hps, pcclr)` (PMWIN 941): nothing to
    /// realize on true-colour surfaces: 0 colours changed (`*pcclr` 0 too),
    /// `PAL_ERROR` for an unknown presentation space.
    pub(super) fn win_realize_palette(&self, tid: u32, hwnd: u32, hps: u32, pcclr: GuestPtr) -> u32 {
        // The window first, as the call names it (round four: it was not
        // checked at all).
        let Some(wm) = self.checked_hwnd(tid, hwnd, false) else { return PAL_ERROR };
        let wrong = match wm.ps_map.get(&hps) {
            None => Some(super::constants::PMERR_INV_HDC),
            Some(ps) if ps.in_area() => Some(super::constants::PMERR_INV_IN_AREA),
            Some(ps) => (ps.palette == 0).then_some(PMERR_NO_PALETTE_SELECTED),
        };
        drop(wm);
        if let Some(error) = wrong { return self.pm_fail_value(tid, error, PAL_ERROR); }
        if !pcclr.is_null() && self.write_at::<u32>(pcclr, 0).is_none() {
            return self.pm_fail_value(tid, super::constants::PMERR_INVALID_PARAMETERS, PAL_ERROR);
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::Loader;

    const TABLE: u32 = 0x2000;
    const OUT: u32 = 0x3000;

    fn gpi(l: &Loader, ordinal: u32, args: &[u32]) -> u32 {
        let arg = |off: u64| args.get((off / 4) as usize - 1).copied().unwrap_or(0);
        l.handle_palette_call(0, ordinal, &arg).expect("a palette call")
    }

    fn put(l: &Loader, at: u32, words: &[u32]) {
        for (i, &w) in words.iter().enumerate() { l.guest_write::<u32>(at + 4 * i as u32, w).unwrap(); }
    }

    #[test]
    fn palettes_are_made_selected_changed_and_deleted() {
        let l = Loader::new_mock();
        let hps = l.shared.window_mgr.lock_or_recover().create_ps(0);
        put(&l, TABLE, &[0x00FF_0000, 0x0000_FF00, 0x0000_00FF]);
        assert_eq!(gpi(&l, 594, &[0, 0, 1, 3, TABLE]), 0, "LCOLF_INDRGB is not taken");
        assert_eq!(gpi(&l, 594, &[0, 0, LCOLF_CONSECRGB, 0, TABLE]), 0, "no entries");
        let hpal = gpi(&l, 594, &[0, 0, LCOLF_CONSECRGB, 3, TABLE]);
        assert_ne!(hpal, 0);
        // Selected: index 1 is the palette's green.
        assert_eq!(gpi(&l, 578, &[hps, hpal]), 0, "none selected before");
        assert_eq!(gpi(&l, 579, &[hps]), hpal);
        assert_eq!(l.shared.window_mgr.lock_or_recover().ps_map[&hps].resolve_color(1), 0x0000_FF00);
        // Only an animating entry animates; one that is set is changed, and
        // the space it is selected in follows.
        put(&l, TABLE, &[0x0112_3456]);
        assert_eq!(gpi(&l, 595, &[hpal, LCOLF_CONSECRGB, 1, 1, TABLE]), 0, "none that animates");
        put(&l, TABLE, &[0x0100_FF00]);
        assert_eq!(gpi(&l, 596, &[hpal, LCOLF_CONSECRGB, 1, 1, TABLE]), 1);
        put(&l, TABLE, &[0x0112_3456]);
        assert_eq!(gpi(&l, 595, &[hpal, LCOLF_CONSECRGB, 1, 1, TABLE]), 1, "one entry changed");
        assert_eq!(l.shared.window_mgr.lock_or_recover().ps_map[&hps].resolve_color(1), 0x0012_3456);
        assert_eq!(gpi(&l, 596, &[hpal, LCOLF_CONSECRGB, 3, 1, TABLE]), 0, "past its end");
        // Asked about.
        assert_eq!(gpi(&l, 597, &[hpal, 0, 0, 0, 0, OUT]), 3, "its size");
        assert_eq!(gpi(&l, 597, &[hpal, 0, 0, 1, 5, OUT]), 2, "from 1");
        assert_eq!((l.guest_read::<u32>(OUT), l.guest_read::<u32>(OUT + 4)), (Some(0x0112_3456), Some(0x0000_00FF)));
        assert_eq!(gpi(&l, 597, &[hpal, 0, LCOLOPT_INDEX, 1, 3, OUT]), 2, "an index comes with its colour");
        assert_eq!((l.guest_read::<u32>(OUT), l.guest_read::<u32>(OUT + 4)), (Some(1), Some(0x0112_3456)));
        assert_eq!(gpi(&l, 597, &[0, hps, 0, 1, 1, OUT]), 1, "the default colours");
        assert_eq!(l.guest_read::<u32>(OUT), Some(super::super::pm_types::default_color(1)));
        assert_eq!(gpi(&l, 667, &[hpal, 0x0000_00F0]), 2, "nearest to near-blue");
        assert_eq!(gpi(&l, 666, &[hpal, 5]), 1);
        assert_eq!(gpi(&l, 597, &[hpal, 0, 0, 0, 0, OUT]), 5);
        assert_eq!(l.win_realize_palette(0, crate::loader::constants::HWND_DESKTOP, hps, GuestPtr::narrow(OUT)), 0);
        // Deleted only once deselected.
        assert_eq!(gpi(&l, 577, &[hpal]), 0);
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, PMERR_PALETTE_SELECTED);
        assert_eq!(gpi(&l, 578, &[hps, 0]), hpal);
        assert_eq!(l.shared.window_mgr.lock_or_recover().ps_map[&hps].resolve_color(1), super::super::pm_types::default_color(1));
        assert_eq!(gpi(&l, 577, &[hpal]), 1);
        assert_eq!(gpi(&l, 577, &[hpal]), 0);
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, PMERR_INV_HPAL);
        assert_eq!(gpi(&l, 578, &[hps, hpal]), PAL_ERROR, "a deleted palette");
        assert_eq!(gpi(&l, 579, &[0xDEAD]), PAL_ERROR);
        assert_eq!(l.win_realize_palette(0, crate::loader::constants::HWND_DESKTOP, hps, GuestPtr::narrow(OUT)), PAL_ERROR);
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, PMERR_NO_PALETTE_SELECTED);
        assert_eq!(l.win_realize_palette(0, crate::loader::constants::HWND_DESKTOP, 0xDEAD, GuestPtr::narrow(OUT)), PAL_ERROR);
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, super::super::constants::PMERR_INV_HDC);
        assert_eq!(l.win_realize_palette(0, 0xDEAD_0001, hps, GuestPtr::narrow(OUT)), PAL_ERROR, "a window that is gone");
    }

    #[test]
    fn the_nearest_entry_is_the_first_of_equals() {
        assert_eq!(nearest_index(&[0x000000, 0xFFFFFF, 0x000000], 0x010101), Some(0));
        assert_eq!(nearest_index(&[0x102030, 0xFF0000], 0xF00000), Some(1));
        assert_eq!(nearest_index(&[], 0), None);
    }
}
