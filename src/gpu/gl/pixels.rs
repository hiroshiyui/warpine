// SPDX-License-Identifier: GPL-3.0-or-later

//! Pictures in a program's memory (OpenGL 1.1 specification, 3.6.1 and
//! 4.3.2): laid out as `glPixelStore` says there, tightly packed on the link.

use super::sizes::{self, BITMAP};

/// `GL_PACK_*` or `GL_UNPACK_*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Store {
    pub swap_bytes: bool,
    pub lsb_first: bool,
    pub row_length: u32,
    pub skip_rows: u32,
    pub skip_pixels: u32,
    pub alignment: u32,
}

impl Default for Store {
    fn default() -> Store { Store { swap_bytes: false, lsb_first: false, row_length: 0, skip_rows: 0, skip_pixels: 0, alignment: 4 } }
}

/// Where a picture is, from its pointer on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// The first byte of its first row, and the bits before its first pel.
    pub start: usize,
    bit: usize,
    stride: usize,
    /// A row's bytes there, and tightly packed.
    there: usize,
    tight: usize,
    rows: usize,
    /// The bytes of one value, which may be swapped; 0 for bits.
    value: usize,
}

impl Store {
    /// Where a picture is; `None` for one OpenGL does not have, or too large.
    pub fn place(&self, format: u32, ty: u32, width: usize, height: usize) -> Option<Place> {
        sizes::image(format, ty, width, height)?;
        let tight = sizes::row(format, ty, width)?;
        let full = if self.row_length > 0 { self.row_length as usize } else { width };
        let (alignment, skip) = (self.alignment as usize, self.skip_pixels as usize);
        let (stride, first, bit, there, value) = if ty == BITMAP {
            (full.div_ceil(8).next_multiple_of(alignment), skip / 8, skip % 8, (skip % 8 + width).div_ceil(8), 0)
        } else {
            let value = sizes::type_size(ty)?;
            // (A value as large as the alignment, or larger, is aligned.)
            (sizes::row(format, ty, full)?.next_multiple_of(alignment.max(value)), sizes::row(format, ty, skip)?, 0, tight, value)
        };
        let start = stride.checked_mul(self.skip_rows as usize)?.checked_add(first)?;
        let place = Place { start, bit, stride, there: if width == 0 { 0 } else { there }, tight, rows: height, value };
        // (The program's memory is asked for all of it at once.)
        (place.start <= sizes::MAX_DATA && place.span() <= sizes::MAX_DATA).then_some(place)
    }

    /// The picture in `span`, the [`Place::span`] bytes at its start, packed
    /// tightly.
    pub fn unpack(&self, place: &Place, span: &[u8]) -> Vec<u8> {
        if place.tight == 0 { return Vec::new(); }
        let mut out = Vec::with_capacity(place.tight * place.rows);
        for y in 0..place.rows {
            let row = &span[y * place.stride..][..place.there];
            if place.value != 0 {
                out.extend_from_slice(row);
                continue;
            }
            let in_order = |b: Option<&u8>| b.map_or(0, |&b| if self.lsb_first { b.reverse_bits() } else { b });
            for x in 0..place.tight {
                let two = u16::from_be_bytes([in_order(row.get(x)), in_order(row.get(x + 1))]);
                out.push((two << place.bit >> 8) as u8);
            }
        }
        self.swap(place, &mut out);
        out
    }

    /// Put the picture `tight` into `span`, what the program has there now.
    /// `width`: its pels in a row.
    pub fn pack(&self, place: &Place, width: usize, tight: &[u8], span: &mut [u8]) {
        let mut tight = tight.to_vec();
        self.swap(place, &mut tight);
        if place.tight == 0 { return; }
        for (y, from) in tight.chunks(place.tight).enumerate().take(place.rows) {
            let row = &mut span[y * place.stride..][..place.there];
            if place.value != 0 {
                row.copy_from_slice(from);
                continue;
            }
            for x in 0..width {
                let bit = from[x / 8] >> (7 - x % 8) & 1;
                let at = place.bit + x;
                let shift = if self.lsb_first { at % 8 } else { 7 - at % 8 };
                row[at / 8] = row[at / 8] & !(1 << shift) | bit << shift;
            }
        }
    }

    fn swap(&self, place: &Place, values: &mut [u8]) {
        if self.swap_bytes && place.value > 1 { for v in values.chunks_exact_mut(place.value) { v.reverse(); } }
    }
}

impl Place {
    /// The bytes from its start to its end.
    pub fn span(&self) -> usize {
        if self.rows == 0 || self.there == 0 { 0 } else { (self.rows - 1).saturating_mul(self.stride).saturating_add(self.there) }
    }

    /// Whether there is nothing between its rows.
    pub fn is_whole(&self) -> bool { self.value != 0 && (self.stride == self.there || self.rows <= 1) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RGB: u32 = 0x1907;
    const LUMINANCE: u32 = 0x1909;
    const UBYTE: u32 = 0x1401;
    const USHORT: u32 = 0x1403;

    /// There and back: what is packed at a place is what is read from it,
    /// and nothing beside it changes.
    fn check(store: Store, format: u32, ty: u32, w: usize, h: usize, span: usize) {
        let place = store.place(format, ty, w, h).unwrap();
        assert_eq!(place.span(), span, "{store:?}");
        let mut tight: Vec<u8> = (0..sizes::image(format, ty, w, h).unwrap()).map(|i| (i * 37 + 1) as u8).collect();
        if ty == BITMAP && !w.is_multiple_of(8) { for row in tight.chunks_mut(w.div_ceil(8)) { *row.last_mut().unwrap() &= 0xFF << (8 - w % 8); } }
        let mut there = vec![0xA5; span];
        store.pack(&place, w, &tight, &mut there);
        let mut back = store.unpack(&place, &there);
        if ty == BITMAP && !w.is_multiple_of(8) { for row in back.chunks_mut(w.div_ceil(8)) { *row.last_mut().unwrap() &= 0xFF << (8 - w % 8); } }
        assert_eq!(back, tight, "{store:?}");
        store.pack(&place, w, &vec![0; tight.len()], &mut there);
        let ones = there.iter().map(|b| b.count_ones()).sum::<u32>();
        let mut beside = vec![0xFF; span];
        store.pack(&place, w, &vec![0; tight.len()], &mut beside);
        assert_eq!(ones, beside.iter().zip(&vec![0xA5u8; span]).map(|(m, b)| (m & b).count_ones()).sum::<u32>());
    }

    #[test]
    fn a_picture_is_where_glpixelstore_says() {
        let d = Store::default();
        check(d, RGB, UBYTE, 3, 2, 12 + 9);
        check(Store { alignment: 1, ..d }, RGB, UBYTE, 3, 2, 18);
        check(Store { alignment: 8, row_length: 5, skip_pixels: 1, skip_rows: 2, ..d }, RGB, UBYTE, 3, 2, 16 + 9);
        check(Store { swap_bytes: true, ..d }, LUMINANCE, USHORT, 3, 2, 8 + 6);
        check(d, RGB, UBYTE, 0, 2, 0);
        check(Store { row_length: 5, ..d }, RGB, UBYTE, 0, 2, 0);
        check(Store { row_length: 9, ..d }, 0x1900, BITMAP, 0, 2, 0);
        assert_eq!(Store { alignment: 8, row_length: 5, skip_pixels: 1, skip_rows: 2, ..d }.place(RGB, UBYTE, 3, 2).unwrap().start, 35);
        assert_eq!(Store { swap_bytes: true, ..d }.unpack(&d.place(LUMINANCE, USHORT, 1, 1).unwrap(), &[1, 2]), [2, 1]);
        assert!(d.place(0x1234, UBYTE, 1, 1).is_none() && Store { row_length: u32::MAX, ..d }.place(RGB, UBYTE, 1, 90_000).is_none());
    }

    #[test]
    fn bits_begin_at_any_pel_and_in_either_order() {
        let d = Store::default();
        for skip_pixels in 0..10 {
            for lsb_first in [false, true] {
                let bits = (skip_pixels as usize % 8 + 11).div_ceil(8);
                check(Store { skip_pixels, lsb_first, row_length: 40, ..d }, 0x1900, BITMAP, 11, 3, 2 * 8 + bits);
            }
        }
        let one = |store: Store, bytes: &[u8]| store.unpack(&store.place(0x1900, BITMAP, 8, 1).unwrap(), bytes);
        assert_eq!(one(d, &[0x81]), [0x81]);
        assert_eq!(one(Store { lsb_first: true, ..d }, &[0x01]), [0x80]);
        assert_eq!(one(Store { skip_pixels: 3, ..d }, &[0b0001_0000, 0b0010_0000]), [0b1000_0001]);
    }
}
