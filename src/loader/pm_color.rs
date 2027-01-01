// SPDX-License-Identifier: GPL-3.0-or-later

//! The logical colour table (PMGPI; the *GPI Reference* and the *GPI
//! Guide*'s "Color and Mix Attributes"): `GpiCreateLogColorTable` (592)
//! and what tells of the colours there are.
//!
//! - The display and Warpine's printer show every colour of 24 bits, so
//!   that the nearest colour is the colour itself, none is dithered, and
//!   `LCOL_REALIZABLE`, which the reference no longer describes, is taken
//!   and changes nothing.
//! - `LCOL_RESET` with `LCOLF_RGB`, and `LCOLF_DEFAULT`, which programs use
//!   to go back to the default table, are taken too (unverified: the page
//!   leaves them out).
//! - `GpiQueryRealColors` counts the colours by their values.

use std::collections::{BTreeSet, HashMap};

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_attrs::{Attr, Prim, Value};
use super::pm_palette::{PMERR_INV_COLOR_FORMAT, PMERR_PALETTE_SELECTED};
use super::Loader;

/// The highest index a colour table takes (`CAPS_COLOR_INDEX`) and the
/// highest colour value.
pub const MAX_COLOR_INDEX: u32 = 0x00FF_FFFF;
/// How many colours the device shows.
const DEVICE_COLORS: u32 = MAX_COLOR_INDEX + 1;
/// `GpiCreateLogColorTable`: as few dithered colours as it can.
const LCOL_REALIZABLE: u32 = 2;
/// `GpiQueryRGBColor`: as the table would be realized.
const LCOLOPT_REALIZED: u32 = 1;
/// `GpiQueryColorData`: a palette is selected.
const LCOLF_PALETTE: u32 = 4;
/// `PMERR_*` of these calls alone.
const PMERR_INV_COLOR_INDEX: u32 = 0x2056;
const PMERR_INV_RGBCOLOR: u32 = 0x20C3;

/// `v`, a LONG of a count, as a length.
fn length(v: u32) -> Result<u32, u32> {
    if (v as i32) < 0 { Err(PMERR_INV_LENGTH_OR_COUNT) } else { Ok(v) }
}

fn options(given: u32, defined: u32) -> Result<(), u32> {
    if given & !defined != 0 { Err(PMERR_INV_COLOR_OPTIONS) } else { Ok(()) }
}

fn rgb_color(v: u32) -> Result<u32, u32> {
    if v > MAX_COLOR_INDEX { Err(PMERR_INV_RGBCOLOR) } else { Ok(v) }
}

fn bytes(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

impl Loader {
    /// The colour table calls by ordinal; `None` for other ordinals.
    pub(super) fn handle_color_call(&self, tid: u32, ordinal: u32, arg: &dyn Fn(u64) -> u32) -> Option<u32> {
        let hps = arg(4);
        let answer = match ordinal {
            592 => {
                // GpiCreateLogColorTable(HPS hps, ULONG flOptions, LONG lFormat, LONG lStart, LONG lCount, PLONG alTable) → BOOL
                self.create_log_color_table(hps, arg(8), arg(12), arg(16), arg(20), arg(24)).map(|()| GPI_OK)
            }
            593 => {
                // GpiQueryLogColorTable(HPS hps, ULONG flOptions, LONG lStart, LONG lCount, PLONG alArray) → LONG
                self.query_log_color_table(hps, arg(8), arg(12), arg(16), arg(20))
            }
            438 => {
                // GpiQueryColorData(HPS hps, LONG lCount, PLONG alArray) → BOOL
                self.query_color_data(hps, arg(8), arg(12)).map(|()| GPI_OK)
            }
            479 => {
                // GpiQueryRGBColor(HPS hps, ULONG flOptions, LONG lColor) → LONG
                let color = arg(12);
                self.of_ps(hps, |ps| {
                    options(arg(8), LCOLOPT_REALIZED)?;
                    if color as i32 == CLR_DEFAULT || ps.check_attr(Attr::Color(Prim::Char), Value::One(color)).is_err() {
                        return Err(PMERR_INV_COLOR_INDEX);
                    }
                    Ok(ps.resolve_color(color))
                })
            }
            439 => {
                // GpiQueryColorIndex(HPS hps, ULONG flOptions, LONG lRgbColor) → LONG
                self.of_ps(hps, |ps| { options(arg(8), 0)?; Ok(ps.nearest_index(rgb_color(arg(12))?)) })
            }
            469 => {
                // GpiQueryNearestColor(HPS hps, ULONG flOptions, LONG lRgbIn) → LONG
                self.of_ps(hps, |_| { options(arg(8), 0)?; rgb_color(arg(12)) })
            }
            480 => {
                // GpiQueryRealColors(HPS hps, ULONG flOptions, LONG lStart, LONG lCount, PLONG alColors) → LONG
                self.query_real_colors(hps, arg(8), arg(12), arg(16), arg(20))
            }
            _ => return None,
        };
        Some(answer.unwrap_or_else(|code| self.pm_fail_value(tid, code, super::pm_gpi_rules::failure_value(ordinal))))
    }

    /// GpiCreateLogColorTable. Without `LCOL_RESET` the entries add up, at
    /// most [`MAX_LOG_COLOR_ENTRIES`] together (code review 2026-12-16).
    fn create_log_color_table(&self, hps: u32, opts: u32, format: u32, start: u32, count: u32, table: u32) -> Result<(), u32> {
        self.of_ps(hps, |ps| if ps.palette != 0 { Err(PMERR_PALETTE_SELECTED) } else { Ok(()) })?;
        options(opts, LCOL_RESET | LCOL_REALIZABLE | LCOL_PURECOLOR)?;
        let count = length(count)?;
        // How many LONGs of the array are read, and an entry from its place.
        let read = |i: u32| (table != 0).then(|| self.guest_read::<u32>(table.checked_add(4 * i)?)).flatten()
            .filter(|&v| v <= MAX_COLOR_INDEX).ok_or(PMERR_INV_COLOR_DATA);
        let entries: Vec<(u32, u32)> = match format {
            LCOLF_DEFAULT | LCOLF_RGB => Vec::new(),
            LCOLF_CONSECRGB => {
                if count > MAX_LOG_COLOR_ENTRIES { return Err(PMERR_INV_LENGTH_OR_COUNT); }
                if start > MAX_COLOR_INDEX + 1 - count { return Err(PMERR_INV_COLOR_START_INDEX); }
                (0..count).map(|i| Ok((start + i, read(i)?))).collect::<Result<_, u32>>()?
            }
            LCOLF_INDRGB => {
                if count & 1 != 0 || count / 2 > MAX_LOG_COLOR_ENTRIES { return Err(PMERR_INV_LENGTH_OR_COUNT); }
                (0..count / 2).map(|k| Ok((read(2 * k)?, read(2 * k + 1)?))).collect::<Result<_, u32>>()?
            }
            _ => return Err(PMERR_INV_COLOR_FORMAT),
        };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let ps = wm.ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS)?;
        let reset = opts & LCOL_RESET != 0 || matches!(format, LCOLF_DEFAULT | LCOLF_RGB);
        let kept = if reset { 0 } else { ps.color_table.len() };
        let added = entries.iter().map(|&(i, _)| i).collect::<BTreeSet<u32>>()
            .into_iter().filter(|i| reset || !ps.color_table.contains_key(i)).count();
        if kept + added > MAX_LOG_COLOR_ENTRIES as usize { return Err(PMERR_INSUFFICIENT_MEMORY); }
        if reset { ps.color_table.clear(); }
        ps.rgb_mode = format == LCOLF_RGB;
        ps.color_options = opts & LCOL_PURECOLOR;
        ps.color_table.extend(entries);
        Ok(())
    }

    /// GpiQueryLogColorTable: `QLCT_RGB` in RGB mode; else the RGB values
    /// of the indices from `start` to the last loaded one
    /// (`QLCT_NOTLOADED` for one that is not) or, with `LCOLOPT_INDEX`,
    /// (index, RGB) pairs. Returns the LONGs written.
    fn query_log_color_table(&self, hps: u32, opts: u32, start: u32, count: u32, array: u32) -> Result<u32, u32> {
        let entries = self.of_ps(hps, |ps| {
            if ps.palette != 0 { return Err(PMERR_PALETTE_SELECTED); }
            Ok((!ps.rgb_mode).then(|| ps.color_entries()))
        })?;
        options(opts, LCOLOPT_INDEX)?;
        let count = length(count)? as usize;
        if start as i32 >= 0 { Ok(()) } else { Err(PMERR_INV_COLOR_START_INDEX) }?;
        let Some(entries) = entries else { return Ok(QLCT_RGB as u32) };
        let last = entries.last().map_or(0, |&(i, _)| i);
        let of_index: HashMap<u32, u32> = entries.iter().copied().collect();
        let there = entries.iter().filter(|&&(i, _)| i >= start).count() * 2;
        let n = if opts & LCOLOPT_INDEX != 0 { there.min(count & !1) } else { count.min((i64::from(last) + 1 - i64::from(start)).max(0) as usize) };
        if n > 0 && (array == 0 || !self.guest_output_ok(array, 4 * n)) { return Err(PMERR_INVALID_PARAMETERS); }
        let values: Vec<u32> = if opts & LCOLOPT_INDEX != 0 {
            entries.iter().filter(|&&(i, _)| i >= start).flat_map(|&(i, rgb)| [i, rgb]).take(n).collect()
        } else {
            (start..).take(n).map(|i| of_index.get(&i).copied().unwrap_or(QLCT_NOTLOADED as u32)).collect()
        };
        self.tell_bytes(array, &bytes(&values))?;
        Ok(n as u32)
    }

    /// GpiQueryColorData: format, lowest and highest index and options of
    /// the colour table or the palette; what is asked for past them is 0.
    fn query_color_data(&self, hps: u32, count: u32, array: u32) -> Result<(), u32> {
        let mut data = self.of_ps(hps, |ps| {
            let last = ps.color_entries().last().map_or(MAX_COLOR_INDEX, |&(i, _)| i);
            Ok(match () {
                () if ps.palette != 0 => vec![LCOLF_PALETTE, 0, (ps.palette_colors.len() as u32).saturating_sub(1), 0],
                () if ps.rgb_mode => vec![LCOLF_RGB, 0, last, ps.color_options],
                () if ps.color_table.is_empty() => vec![LCOLF_DEFAULT, 0, last, ps.color_options],
                () => vec![LCOLF_INDRGB, 0, last, ps.color_options],
            })
        })?;
        let count = length(count)? as usize;
        if count > 0 && (array == 0 || !count.checked_mul(4).is_some_and(|n| self.guest_output_ok(array, n))) { return Err(PMERR_INVALID_PARAMETERS); }
        data.resize(count, 0);
        self.tell_bytes(array, &bytes(&data))
    }

    /// GpiQueryRealColors: the device's colours from the `start`-th on, or
    /// pairs of the index of each in the colour table (`CLR_NOINDEX`: none)
    /// and its value. Returns the LONGs written.
    fn query_real_colors(&self, hps: u32, opts: u32, start: u32, count: u32, array: u32) -> Result<u32, u32> {
        let (rgb_mode, entries) = self.of_ps(hps, |ps| Ok((ps.rgb_mode, ps.color_entries())))?;
        options(opts, LCOLOPT_INDEX)?;
        let count = length(count)?;
        if start >= DEVICE_COLORS { return Err(PMERR_INV_COLOR_START_INDEX); }
        let pairs = opts & LCOLOPT_INDEX != 0;
        let colors = (if pairs { count / 2 } else { count }).min(DEVICE_COLORS - start);
        let n = if pairs { 2 * colors } else { colors };
        if n > 0 && (array == 0 || !self.guest_output_ok(array, 4 * n as usize)) { return Err(PMERR_INVALID_PARAMETERS); }
        // The lowest index of each colour.
        let index: HashMap<u32, u32> = entries.iter().rev().map(|&(i, rgb)| (rgb, i)).collect();
        let index_of = |rgb: u32| if rgb_mode { rgb } else { index.get(&rgb).copied().unwrap_or(CLR_NOINDEX as u32) };
        let values: Vec<u32> = (start..start + colors)
            .flat_map(|rgb| [pairs.then(|| index_of(rgb)), Some(rgb)]).flatten().collect();
        self.tell_bytes(array, &bytes(&values))?;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_region::testing::{gpi, last_error, setup};
    use super::*;

    const TABLE: u32 = 0x4000;
    const OUT: u32 = 0x4200;
    const CREATE: u32 = 592;
    const QUERY: u32 = 593;

    fn put(l: &Loader, values: &[u32]) {
        l.guest_write_bytes(TABLE, &bytes(values)).unwrap();
    }
    fn told(l: &Loader, n: u32) -> Vec<u32> {
        (0..n).map(|i| l.guest_read::<u32>(OUT + 4 * i).unwrap()).collect()
    }

    #[test]
    fn bad_tables_name_their_errors() {
        let (l, _, hps) = setup();
        put(&l, &[1, 0x0100_0000, 0, 0]);
        for (what, args, error) in [
            ("no such option", [hps, 8, LCOLF_RGB, 0, 0, 0], PMERR_INV_COLOR_OPTIONS),
            ("no such format", [hps, 0, 4, 0, 0, 0], PMERR_INV_COLOR_FORMAT),
            ("half a pair", [hps, 0, LCOLF_INDRGB, 0, 3, TABLE], PMERR_INV_LENGTH_OR_COUNT),
            ("a count below 0", [hps, 0, LCOLF_CONSECRGB, 0, u32::MAX, TABLE], PMERR_INV_LENGTH_OR_COUNT),
            ("a start below 0", [hps, 0, LCOLF_CONSECRGB, u32::MAX, 1, TABLE], PMERR_INV_COLOR_START_INDEX),
            ("a high byte", [hps, 0, LCOLF_INDRGB, 0, 2, TABLE], PMERR_INV_COLOR_DATA),
            ("no table", [hps, 0, LCOLF_CONSECRGB, 0, 1, 0], PMERR_INV_COLOR_DATA),
            ("no space", [0xBAD, 0, LCOLF_RGB, 0, 0, 0], PMERR_INV_HPS),
        ] {
            assert_eq!((gpi(&l, CREATE, &args), last_error(&l)), (0, error), "{what}");
        }
        assert_eq!(gpi(&l, 438, &[hps, 1, OUT]), 1);
        assert_eq!(told(&l, 1), [LCOLF_DEFAULT], "none of them changed the table");
        // The last index there is, and one past it.
        put(&l, &[1, 2]);
        assert_eq!(gpi(&l, CREATE, &[hps, 0, LCOLF_CONSECRGB, MAX_COLOR_INDEX, 1, TABLE]), 1);
        assert_eq!((gpi(&l, CREATE, &[hps, 0, LCOLF_CONSECRGB, MAX_COLOR_INDEX, 2, TABLE]), last_error(&l)), (0, PMERR_INV_COLOR_START_INDEX));
    }

    #[test]
    fn the_table_is_told_with_its_gaps() {
        let (l, _, hps) = setup();
        assert_eq!(gpi(&l, QUERY, &[hps, 0, 0, 40, OUT]), 16, "the default colours");
        put(&l, &[18, 0x0012_3456]);
        assert_eq!(gpi(&l, CREATE, &[hps, LCOL_PURECOLOR, LCOLF_INDRGB, 0, 2, TABLE]), 1);
        assert_eq!(gpi(&l, QUERY, &[hps, 0, 16, 40, OUT]), 3);
        assert_eq!(told(&l, 3), [u32::MAX, u32::MAX, 0x0012_3456]);
        assert_eq!(gpi(&l, QUERY, &[hps, LCOLOPT_INDEX, 16, 41, OUT]), 2);
        assert_eq!(told(&l, 2), [18, 0x0012_3456]);
        assert_eq!(gpi(&l, QUERY, &[hps, 0, 19, 40, OUT]), 0, "past the last");
        assert_eq!(gpi(&l, 438, &[hps, 6, OUT]), 1);
        assert_eq!(told(&l, 6), [LCOLF_INDRGB, 0, 18, LCOL_PURECOLOR, 0, 0]);
        gpi(&l, CREATE, &[hps, LCOL_RESET, LCOLF_RGB, 0, 0, 0]);
        assert_eq!(gpi(&l, QUERY, &[hps, 0, 0, 40, OUT]), QLCT_RGB as u32);
    }

    #[test]
    fn the_devices_colours() {
        let (l, _, hps) = setup();
        assert_eq!(gpi(&l, 469, &[hps, 0, 0x0012_3457]), 0x0012_3457);
        assert_eq!((gpi(&l, 469, &[hps, 0, 0x0112_3457]), last_error(&l)), (u32::MAX, PMERR_INV_RGBCOLOR));
        assert_eq!((gpi(&l, 439, &[hps, 1, 0]), last_error(&l)), (u32::MAX, PMERR_INV_COLOR_OPTIONS));
        assert_eq!((gpi(&l, 479, &[hps, 0, CLR_DEFAULT as u32]), last_error(&l)), (u32::MAX, PMERR_INV_COLOR_INDEX));
        assert_eq!(gpi(&l, 480, &[hps, 0, 5, 2, OUT]), 2);
        assert_eq!(told(&l, 2), [5, 6]);
        assert_eq!(gpi(&l, 480, &[hps, LCOLOPT_INDEX, 0xFE, 5, OUT]), 4);
        assert_eq!(told(&l, 4), [CLR_NOINDEX as u32, 0xFE, 1, 0xFF], "blue is index 1");
        assert_eq!(gpi(&l, 480, &[hps, 0, MAX_COLOR_INDEX, 9, OUT]), 1, "the last one");
        assert_eq!((gpi(&l, 480, &[hps, 0, DEVICE_COLORS, 9, OUT]), last_error(&l)), (u32::MAX, PMERR_INV_COLOR_START_INDEX));
    }
}
