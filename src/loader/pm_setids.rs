// SPDX-License-Identifier: GPL-3.0-or-later

//! Local identifiers (PMGPI; the *GPI Reference*): the logical fonts of
//! `GpiCreateLogFont` (368) and the bitmaps `GpiSetBitmapId` (508) tags,
//! which the character, marker and pattern sets name; what tells of them,
//! and `GpiDeleteSetId` (378).
//!
//! - 0 is the default font: `GpiCreateLogFont` changes it,
//!   `GpiDeleteSetId` brings the original one back.
//! - An identifier in use as the pattern or marker set is not defined
//!   anew, and one in use as any set is not deleted (`PMERR_SETID_IN_USE`);
//!   `LCID_ALL` then deletes nothing (unverified).
//! - Warpine's fonts have no kerning pairs (`FONTMETRICS.sKerningPairs`).

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_attrs::Attr;
use super::pm_fontdlg::{choice_from_fattrs, fattrs_for, FATTRS_SIZE, FATTR_SEL_STRIKEOUT, FATTR_SEL_UNDERSCORE};
use super::pm_types::{LogFont, LogicalFont, PresentationSpace};
use super::Loader;
use crate::gui::font::{self, FontSpec};

/// `GpiCreateLogFont`: a font like the one asked for is there.
pub const FONT_MATCH: u32 = 2;
/// `FATTRS` (Warp 4's `pmgpi.h`): `fsSelection`, `szFacename` and
/// `lMaxBaselineExt`.
pub const FATTRS_OFF_SELECTION: usize = 2;
pub const FATTRS_OFF_FACENAME: usize = 8;
pub const FATTRS_OFF_MAXBASELINEEXT: usize = 44;
pub const FACESIZE: usize = 32;
const FATTR_SEL_ITALIC: u16 = 0x0001;
pub const FATTR_SEL_BOLD: u16 = 0x0020;
/// `fsSelection`'s lines: what `LogFont::lines` keeps.
pub const FATTR_SEL_LINES: u16 = FATTR_SEL_UNDERSCORE | FATTR_SEL_STRIKEOUT;
/// The length of a logical font's name (`STR8`).
pub const FONT_NAME_LEN: usize = 8;
/// `LCIDT_FONT`, `LCIDT_BITMAP`: what an identifier stands for.
const LCIDT_FONT: u32 = 6;
const LCIDT_BITMAP: u32 = 7;
/// `PMERR_*` of these calls alone.
const PMERR_INV_FONT_ATTRS: u32 = 0x2072;
const PMERR_SETID_NOT_FOUND: u32 = 0x2103;
const PMERR_ID_HAS_NO_BITMAP: u32 = 0x2036;
const PMERR_BITMAP_IN_USE: u32 = 0x2008;

/// The sets that name an identifier.
const SETS: [Attr; 3] = [Attr::CharSet, Attr::MarkerSet, Attr::PatternSet];

impl PresentationSpace {
    /// The identifiers in use, lowest first: each with what it stands for
    /// and its font's name.
    fn set_ids(&self) -> Vec<(u32, u32, [u8; FONT_NAME_LEN])> {
        let mut ids: Vec<_> = self.log_fonts.iter().map(|(&id, f)| (id, LCIDT_FONT, f.name))
            .chain(self.bitmap_ids.keys().map(|&id| (id, LCIDT_BITMAP, [0; FONT_NAME_LEN]))).collect();
        ids.sort_unstable();
        ids
    }
}

/// `lcid` as an identifier of `first`..254.
fn set_id(lcid: u32, first: u32) -> Result<u32, u32> {
    if (first..=LCID_LAST).contains(&lcid) { Ok(lcid) } else { Err(PMERR_INV_SETID) }
}

impl Loader {
    /// The calls about local identifiers and fonts; `None` for other
    /// ordinals.
    pub(super) fn handle_setid_call(&self, tid: u32, ordinal: u32, arg: &dyn Fn(u64) -> u32) -> Option<u32> {
        let hps = arg(4);
        let answer = match ordinal {
            368 => {
                // GpiCreateLogFont(HPS hps, PSTR8 pszLocalID, LONG lcid, PFATTRS pfatfs) → LONG
                self.create_log_font(hps, arg(8), arg(12), arg(16)).map(|()| FONT_MATCH)
            }
            378 => {
                // GpiDeleteSetId(HPS hps, LONG lcid) → BOOL
                self.delete_set_id(hps, arg(8)).map(|()| GPI_OK)
            }
            508 => {
                // GpiSetBitmapId(HPS hps, HBITMAP hbm, LONG lcid) → BOOL
                self.set_bitmap_id(hps, arg(8), arg(12)).map(|()| GPI_OK)
            }
            427 => {
                // GpiQueryBitmapHandle(HPS hps, LONG lcid) → HBITMAP
                set_id(arg(8), LCID_FIRST).and_then(|id| self.of_ps(hps, |ps| ps.bitmap_ids.get(&id).copied().ok_or(PMERR_ID_HAS_NO_BITMAP)))
            }
            470 => {
                // GpiQueryNumberSetIds(HPS hps) → LONG
                self.of_ps(hps, |ps| Ok((ps.log_fonts.len() + ps.bitmap_ids.len()) as u32))
            }
            486 => {
                // GpiQuerySetIds(HPS hps, LONG lCount, PLONG alTypes, PSTR8 aNames, PLONG allcids) → BOOL
                self.query_set_ids(hps, arg(8), arg(12), arg(16), arg(20)).map(|()| GPI_OK)
            }
            574 => {
                // GpiQueryLogicalFont(HPS hps, LONG lcid, PSTR8 name, PFATTRS attrs, LONG length) → BOOL
                self.query_logical_font(hps, arg(8), arg(12), arg(16), arg(20)).map(|()| GPI_OK)
            }
            442 => {
                // GpiQueryDefCharBox(HPS hps, PSIZEL psizlSize) → BOOL: the system font's, as GpiQueryCharBox tells it
                self.of_ps(hps, |_| Ok(())).and_then(|()| {
                    let m = font::metrics(FontSpec::system());
                    self.tell_bytes(arg(8), &[m.max_char_width, m.line_height].map(i32::to_le_bytes).concat())
                }).map(|()| GPI_OK)
            }
            456 => {
                // GpiQueryKerningPairs(HPS hps, LONG lCount, PKERNINGPAIRS akrnprData) → LONG
                self.of_ps(hps, |_| if (arg(8) as i32) < 0 { Err(PMERR_INV_LENGTH_OR_COUNT) } else { Ok(0) })
            }
            _ => return None,
        };
        Some(answer.unwrap_or_else(|code| self.pm_fail_value(tid, code, super::pm_gpi_rules::failure_value(ordinal))))
    }

    /// `f` of presentation space `hps`.
    pub(super) fn of_ps<T>(&self, hps: u32, f: impl FnOnce(&PresentationSpace) -> Result<T, u32>) -> Result<T, u32> {
        f(self.shared.window_mgr.lock_or_recover().ps_map.get(&hps).ok_or(PMERR_INV_HPS)?)
    }

    /// Write a query's answer at `ptr`.
    pub(super) fn tell_bytes(&self, ptr: u32, bytes: &[u8]) -> Result<(), u32> {
        if bytes.is_empty() { return Ok(()); }
        if ptr == 0 { return Err(PMERR_INVALID_PARAMETERS); }
        self.guest_write_bytes(ptr, bytes).ok_or(PMERR_INVALID_PARAMETERS)
    }

    /// GpiCreateLogFont: the face `attrs` asks for, mapped onto Warpine's
    /// fonts, for identifier `lcid`.
    fn create_log_font(&self, hps: u32, name: u32, lcid: u32, attrs: u32) -> Result<(), u32> {
        let id = set_id(lcid, LCID_DEFAULT)?;
        let attrs: [u8; FATTRS_SIZE] = (attrs != 0).then(|| self.guest_read_bytes(attrs, FATTRS_SIZE)).flatten()
            .and_then(|b| b.try_into().ok()).ok_or(PMERR_INV_FONT_ATTRS)?;
        // The name may be null.
        let name = (name != 0).then(|| self.guest_read_bytes(name, FONT_NAME_LEN)).flatten()
            .and_then(|b| b.try_into().ok()).unwrap_or_default();
        let half = |at: usize| u16::from_le_bytes([attrs[at], attrs[at + 1]]);
        let selection = half(FATTRS_OFF_SELECTION);
        let face: Vec<u8> = attrs[FATTRS_OFF_FACENAME..][..FACESIZE].iter().copied().take_while(|&b| b != 0).collect();
        let face = super::codepage::cp_decode(&face, self.ps_codepage(hps));
        let at = FATTRS_OFF_MAXBASELINEEXT;
        let height = i32::from_le_bytes([attrs[at], attrs[at + 1], attrs[at + 2], attrs[at + 3]]);
        let spec = FontSpec::from_facename(&face, selection & FATTR_SEL_BOLD != 0, selection & FATTR_SEL_ITALIC != 0, height.max(0) as u32);
        log::debug!("  GpiCreateLogFont(hps={hps}, lcid={id}, face='{face}') → {spec:?}");
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let ps = wm.ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS)?;
        let is_set = id != LCID_DEFAULT && [Attr::MarkerSet, Attr::PatternSet].iter().any(|&s| ps.attr(s) == id);
        if is_set || ps.bitmap_ids.contains_key(&id) { return Err(PMERR_SETID_IN_USE); }
        ps.log_fonts.insert(id, LogicalFont { font: LogFont { spec, lines: selection & FATTR_SEL_LINES }, name, attrs });
        Ok(())
    }

    fn delete_set_id(&self, hps: u32, lcid: u32) -> Result<(), u32> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let ps = wm.ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS)?;
        if lcid == LCID_ALL {
            if SETS.iter().any(|&s| ps.attr(s) != LCID_DEFAULT) { return Err(PMERR_SETID_IN_USE); }
            ps.log_fonts.clear();
            ps.bitmap_ids.clear();
            return Ok(());
        }
        let id = set_id(lcid, LCID_DEFAULT)?;
        if id != LCID_DEFAULT && SETS.iter().any(|&s| ps.attr(s) == id) { return Err(PMERR_SETID_IN_USE); }
        let there = ps.log_fonts.remove(&id).is_some() | ps.bitmap_ids.remove(&id).is_some();
        if there || id == LCID_DEFAULT { Ok(()) } else { Err(PMERR_SETID_NOT_FOUND) }
    }

    /// GpiSetBitmapId: tag a bitmap, for a pattern set (round eight P7).
    fn set_bitmap_id(&self, hps: u32, hbm: u32, lcid: u32) -> Result<(), u32> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let known = wm.bitmaps.contains_key(&hbm) && !wm.is_own_page(hbm);
        let selected = wm.bitmap_owner(hbm).is_some();
        let ps = wm.ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS)?;
        if !known { return Err(PMERR_INV_HBITMAP); }
        let id = set_id(lcid, LCID_FIRST)?;
        if ps.log_fonts.contains_key(&id) || ps.bitmap_ids.contains_key(&id) { return Err(PMERR_SETID_IN_USE); }
        if selected { return Err(PMERR_BITMAP_IN_USE); }
        ps.bitmap_ids.insert(id, hbm);
        Ok(())
    }

    fn query_set_ids(&self, hps: u32, count: u32, types: u32, names: u32, ids: u32) -> Result<(), u32> {
        let mut found = self.of_ps(hps, |ps| Ok(ps.set_ids()))?;
        if (count as i32) < 0 { return Err(PMERR_INV_LENGTH_OR_COUNT); }
        let count = count as usize;
        // The three arrays before any is written (ADR-0193 rule 6).
        let fits = |at: u32, unit: usize| count == 0 || (at != 0 && count.checked_mul(unit).is_some_and(|n| self.guest_output_ok(at, n)));
        if !fits(types, 4) || !fits(names, FONT_NAME_LEN) || !fits(ids, 4) { return Err(PMERR_INVALID_PARAMETERS); }
        // Of what is past the last one the types and identifiers are 0; the
        // names are left alone.
        found.truncate(count);
        self.tell_bytes(names, &found.iter().flat_map(|f| f.2).collect::<Vec<u8>>())?;
        found.resize(count, (0, 0, [0; FONT_NAME_LEN]));
        self.tell_bytes(types, &found.iter().flat_map(|f| f.1.to_le_bytes()).collect::<Vec<u8>>())?;
        self.tell_bytes(ids, &found.iter().flat_map(|f| f.0.to_le_bytes()).collect::<Vec<u8>>())
    }

    /// GpiQueryLogicalFont: the first `length` bytes of the attributes
    /// `lcid` was made with, and its name; of the default font as it was,
    /// those that ask for it.
    fn query_logical_font(&self, hps: u32, lcid: u32, name: u32, attrs: u32, length: u32) -> Result<(), u32> {
        let id = set_id(lcid, LCID_DEFAULT)?;
        let (font, tagged) = self.of_ps(hps, |ps| Ok((ps.log_fonts.get(&id).copied(), ps.bitmap_ids.contains_key(&id))))?;
        if tagged { return Err(PMERR_SETID_IN_USE); }
        if (length as i32) < 0 { return Err(PMERR_INV_LENGTH_OR_COUNT); }
        let (its_name, its_attrs) = match font {
            Some(f) => (f.name, f.attrs),
            None if id == LCID_DEFAULT => ([0; FONT_NAME_LEN], fattrs_for(&choice_from_fattrs(&[]), 0)),
            None => return Err(PMERR_INV_SETID),
        };
        let length = (length as usize).min(FATTRS_SIZE);
        if name == 0 || !self.guest_output_ok(name, FONT_NAME_LEN) || (length > 0 && (attrs == 0 || !self.guest_output_ok(attrs, length))) {
            return Err(PMERR_INVALID_PARAMETERS);
        }
        self.tell_bytes(name, &its_name)?;
        self.tell_bytes(attrs, &its_attrs[..length])
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_region::testing::{gpi, last_error, setup};
    use super::*;

    const ATTRS: u32 = 0x4000;
    const NAME: u32 = 0x4100;
    const OUT: u32 = 0x4200;
    const CREATE: u32 = 368;
    const DELETE_SET_ID: u32 = 378;
    const SET_CHAR_SET: u32 = 513;

    fn font(l: &Loader) {
        let mut a = fattrs_for(&choice_from_fattrs(&[]), 850);
        a[2..4].copy_from_slice(&FATTR_SEL_BOLD.to_le_bytes());
        l.guest_write_bytes(ATTRS, &a).unwrap();
        l.guest_write_bytes(NAME, b"MYFONT\0\0").unwrap();
    }

    #[test]
    fn a_set_in_use_is_kept() {
        let (l, _, hps) = setup();
        font(&l);
        assert_eq!(gpi(&l, CREATE, &[hps, NAME, 7, ATTRS]), FONT_MATCH);
        assert_eq!(gpi(&l, SET_CHAR_SET, &[hps, 7]), 1);
        assert_eq!(gpi(&l, CREATE, &[hps, 0, 7, ATTRS]), FONT_MATCH, "the character set's may be replaced");
        for id in [7, LCID_ALL] {
            assert_eq!((gpi(&l, DELETE_SET_ID, &[hps, id]), last_error(&l)), (0, PMERR_SETID_IN_USE));
        }
        gpi(&l, SET_CHAR_SET, &[hps, 0]);
        assert_eq!(gpi(&l, DELETE_SET_ID, &[hps, 7]), 1);
        assert_eq!((gpi(&l, DELETE_SET_ID, &[hps, 7]), last_error(&l)), (0, PMERR_SETID_NOT_FOUND));
        assert_eq!((gpi(&l, DELETE_SET_ID, &[hps, 255]), last_error(&l)), (0, PMERR_INV_SETID));
        // A marker set is not even replaced.
        gpi(&l, CREATE, &[hps, NAME, 7, ATTRS]);
        assert_eq!(gpi(&l, 535, &[hps, 7]), 1);
        assert_eq!((gpi(&l, CREATE, &[hps, NAME, 7, ATTRS]), last_error(&l)), (0, PMERR_SETID_IN_USE));
        assert_eq!((gpi(&l, CREATE, &[hps, NAME, 8, 0]), last_error(&l)), (0, PMERR_INV_FONT_ATTRS));
        // Another identifier would let the table grow without end.
        for id in [255, 0x1000, LCID_ALL] {
            assert_eq!((gpi(&l, CREATE, &[hps, NAME, id, ATTRS]), last_error(&l)), (0, PMERR_INV_SETID));
        }
    }

    #[test]
    fn the_default_font_is_changed_and_brought_back() {
        let (l, _, hps) = setup();
        font(&l);
        let bold = || l.shared.window_mgr.lock_or_recover().ps_map[&hps].current_font().bold;
        assert!(!bold());
        assert_eq!(gpi(&l, CREATE, &[hps, NAME, 0, ATTRS]), FONT_MATCH);
        assert!(bold());
        assert_eq!(gpi(&l, 470, &[hps]), 1);
        assert_eq!(gpi(&l, DELETE_SET_ID, &[hps, 0]), 1);
        assert!(!bold());
        assert_eq!(gpi(&l, DELETE_SET_ID, &[hps, 0]), 1, "as it was already");
    }

    #[test]
    fn identifiers_and_fonts_are_told() {
        let (l, _, hps) = setup();
        font(&l);
        gpi(&l, CREATE, &[hps, NAME, 9, ATTRS]);
        gpi(&l, CREATE, &[hps, 0, 3, ATTRS]);
        l.guest_write_bytes(OUT, &[0xFF; 0x60]).unwrap();
        assert_eq!(gpi(&l, 486, &[hps, 3, OUT, OUT + 0x20, OUT + 0x40]), 1);
        let longs = |at| [0, 4, 8].map(|i| l.guest_read::<u32>(at + i).unwrap());
        assert_eq!((longs(OUT), longs(OUT + 0x40)), ([LCIDT_FONT, LCIDT_FONT, 0], [3, 9, 0]));
        assert_eq!(l.guest_read_bytes(OUT + 0x28, 8).unwrap(), b"MYFONT\0\0");
        assert_eq!((gpi(&l, 486, &[hps, u32::MAX, OUT, OUT, OUT]), last_error(&l)), (0, PMERR_INV_LENGTH_OR_COUNT));
        // Part of a font's attributes.
        l.guest_write_bytes(OUT, &[0xFF; 0x60]).unwrap();
        assert_eq!(gpi(&l, 574, &[hps, 9, OUT, OUT + 8, 4]), 1);
        assert_eq!(l.guest_read_bytes(OUT, 14).unwrap(), b"MYFONT\0\0\x38\0\x20\0\xFF\xFF");
        assert_eq!((gpi(&l, 574, &[hps, 4, OUT, OUT + 8, 4]), last_error(&l)), (0, PMERR_INV_SETID));
        assert_eq!(gpi(&l, 574, &[hps, 0, OUT, OUT + 8, 4]), 1, "the default font");
    }
}
