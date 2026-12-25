// SPDX-License-Identifier: GPL-3.0-or-later

//! Pictures in a program's memory (OpenGL ES 3.2 specification, 8.4 and
//! 16.1): where `glPixelStorei` says. They are sent as they lie there, from
//! their first pel to their last, and the driver has the same state.

use super::super::gl::sizes::MAX_DATA;
use super::tables::o;

/// `GL_UNPACK_*` or `GL_PACK_*`, which has no images.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Store {
    pub row_length: u32,
    pub image_height: u32,
    pub skip_rows: u32,
    pub skip_pixels: u32,
    pub skip_images: u32,
    pub alignment: u32,
}

impl Default for Store {
    fn default() -> Store { Store { row_length: 0, image_height: 0, skip_rows: 0, skip_pixels: 0, skip_images: 0, alignment: 4 } }
}

/// `glPixelStorei`'s names, in the order of [`Store`]'s members.
pub const UNPACK: [u32; 6] = [0x0CF2, 0x806E, 0x0CF3, 0x0CF4, 0x806D, 0x0CF5];
pub const PACK: [u32; 6] = [0x0D02, 0, 0x0D03, 0x0D04, 0, 0x0D05];
/// The alignment's place among them: the only one version 2 has.
pub const ALIGNMENT: usize = 5;

impl Store {
    /// From values in the order of [`UNPACK`].
    pub fn of(v: [u32; 6]) -> Store {
        Store { row_length: v[0], image_height: v[1], skip_rows: v[2], skip_pixels: v[3], skip_images: v[4], alignment: v[5] }
    }

    /// Set `name` if it is one of `names`, [`UNPACK`] or [`PACK`], and
    /// OpenGL ES takes the value.
    pub fn set(&mut self, names: &[u32; 6], name: u32, value: i32) {
        let Ok(v) = u32::try_from(value) else { return };
        let Some(i) = names.iter().position(|&n| n == name && n != 0) else { return };
        if i == ALIGNMENT && !matches!(v, 1 | 2 | 4 | 8) { return; }
        *[&mut self.row_length, &mut self.image_height, &mut self.skip_rows, &mut self.skip_pixels, &mut self.skip_images, &mut self.alignment][i] = v;
    }
}

/// A picture among a call's arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Picture {
    pub format: u32,
    pub ty: u32,
    size: [u32; 3],
    /// Whether it has images behind each other, as a 3D texture.
    is_deep: bool,
}

/// The picture of call `ordinal`, whose arguments are `a`, and its
/// pointer's place among them.
pub fn picture(ordinal: u32, a: &[u64]) -> Option<(Picture, usize)> {
    let of = |i: usize| a.get(i).map_or(0, |&v| v as u32);
    let flat = |format, ty, w, h| Picture { format: of(format), ty: of(ty), size: [of(w), of(h), 1], is_deep: false };
    let deep = |format, ty, w: usize| Picture { format: of(format), ty: of(ty), size: [of(w), of(w + 1), of(w + 2)], is_deep: true };
    Some(match ordinal {
        o::glTexImage2D => (flat(6, 7, 3, 4), 8),
        o::glTexSubImage2D => (flat(6, 7, 4, 5), 8),
        o::glTexImage3D => (deep(7, 8, 3), 9),
        o::glTexSubImage3D => (deep(8, 9, 5), 10),
        o::glReadPixels => (flat(4, 5, 2, 3), 6),
        o::glReadnPixels => (flat(4, 5, 2, 3), 7),
        _ => return None,
    })
}

/// The bytes of a pel; `None` for what OpenGL ES does not have.
pub fn pel(format: u32, ty: u32) -> Option<usize> {
    let packed = match ty {
        // GL_UNSIGNED_SHORT_5_6_5, _4_4_4_4, _5_5_5_1, and two of BGRA's
        0x8363 | 0x8033 | 0x8034 | 0x8365 | 0x8366 => Some(2),
        // GL_UNSIGNED_INT_2_10_10_10_REV, _10F_11F_11F_REV, _5_9_9_9_REV, _24_8
        0x8368 | 0x8C3B | 0x8C3E | 0x84FA => Some(4),
        // GL_FLOAT_32_UNSIGNED_INT_24_8_REV
        0x8DAD => Some(8),
        _ => None,
    };
    let values = match format {
        // GL_STENCIL_INDEX, _DEPTH_COMPONENT, _RED, _ALPHA, _LUMINANCE, _RED_INTEGER
        0x1901..=0x1903 | 0x1906 | 0x1909 | 0x8D94 => 1,
        // GL_LUMINANCE_ALPHA, _RG, _RG_INTEGER
        0x190A | 0x8227 | 0x8228 => 2,
        // GL_RGB, _RGB_INTEGER, _SRGB_EXT
        0x1907 | 0x8D98 | 0x8C40 => 3,
        // GL_RGBA, _RGBA_INTEGER, _BGRA_EXT, _SRGB_ALPHA_EXT
        0x1908 | 0x8D99 | 0x80E1 | 0x8C42 => 4,
        // GL_DEPTH_STENCIL
        0x84F9 => return packed,
        _ => return None,
    };
    packed.or_else(|| Some(values * value_size(ty)?))
}

/// The bytes of a value of `ty`, one that has no parts.
pub fn value_size(ty: u32) -> Option<usize> {
    Some(match ty {
        0x1400 | 0x1401 => 1,
        // GL_HALF_FLOAT, and GL_HALF_FLOAT_OES
        0x1402 | 0x1403 | 0x140B | 0x8D61 => 2,
        0x1404..=0x1406 => 4,
        _ => return None,
    })
}

/// Where a picture lies, from its pointer on: its first pel's byte, and the
/// steps between its rows and images.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place { pub start: usize, stride: usize, image: usize, row: usize, rows: usize, images: usize }

impl Picture {
    /// `None`: a negative size, or a picture that is too large, or none of
    /// OpenGL ES'.
    pub fn place(&self, store: &Store) -> Option<Place> {
        let [w, h, d] = self.size.map(|v| i32::try_from(v).ok().map(|v| v as usize));
        let (w, h, d) = (w?, h?, d?);
        let pel = pel(self.format, self.ty)?;
        let or = |v: u32, other: usize| if v == 0 { other } else { v as usize };
        let stride = or(store.row_length, w).checked_mul(pel)?.checked_next_multiple_of(store.alignment.max(1) as usize)?;
        let image = if self.is_deep { or(store.image_height, h).checked_mul(stride)? } else { 0 };
        let skipped = if self.is_deep { (store.skip_images as usize).checked_mul(image)? } else { 0 };
        let start = skipped.checked_add((store.skip_rows as usize).checked_mul(stride)?)?.checked_add((store.skip_pixels as usize).checked_mul(pel)?)?;
        let place = Place { start, stride, image, row: w.checked_mul(pel)?, rows: h, images: d };
        (start <= isize::MAX as usize && place.span()? <= MAX_DATA).then_some(place)
    }
}

impl Place {
    fn span(&self) -> Option<usize> {
        if self.row == 0 || self.rows == 0 || self.images == 0 { return Some(0); }
        (self.images - 1).checked_mul(self.image)?.checked_add((self.rows - 1).checked_mul(self.stride)?)?.checked_add(self.row)
    }

    /// The bytes from its first pel to its last.
    pub fn bytes(&self) -> usize { self.span().unwrap_or(0) }

    /// Each row's bytes among them.
    pub fn rows(&self) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
        // (Rows of nothing may be any number, and anywhere.)
        let images = if self.bytes() == 0 { 0 } else { self.images };
        (0..images).flat_map(move |z| (0..self.rows).map(move |y| {
            let at = z * self.image + y * self.stride;
            at..at + self.row
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RGBA: u32 = 0x1908;
    const UBYTE: u32 = 0x1401;

    #[test]
    fn pels_have_their_sizes() {
        for (format, ty, n) in [(RGBA, UBYTE, 4), (0x1907, 0x8363, 2), (0x8D98, 0x1405, 12), (0x84F9, 0x84FA, 4), (0x84F9, 0x8DAD, 8), (0x8227, 0x140B, 4), (0x1902, 0x1403, 2)] {
            assert_eq!(pel(format, ty), Some(n), "{format:#x} {ty:#x}");
        }
        assert_eq!([pel(0x84F9, UBYTE), pel(0x1900, UBYTE), pel(RGBA, 0x140A)], [None; 3]);
    }

    #[test]
    fn a_picture_lies_as_the_state_says() {
        // 3 pels of 3 bytes: rows of 12, the last one 9 long.
        let args = |w, h, d| [0, 0, 0, 0, 0, w, h, d, 0x1907, u64::from(UBYTE), 0];
        let place = |store: &Store, w, h, d| picture(o::glTexSubImage3D, &args(w, h, d)).unwrap().0.place(store);
        let p = place(&Store::default(), 3, 2, 2).unwrap();
        assert_eq!((p.start, p.bytes()), (0, 3 * 12 + 9));
        assert_eq!(p.rows().collect::<Vec<_>>(), [0..9, 12..21, 24..33, 36..45]);
        let store = Store { row_length: 5, image_height: 4, skip_rows: 1, skip_pixels: 2, skip_images: 1, alignment: 1 };
        let p = place(&store, 3, 2, 2).unwrap();
        assert_eq!((p.start, p.bytes()), (60 + 15 + 6, 60 + 15 + 9));
        assert_eq!(place(&store, 0, 2, 2).unwrap().bytes(), 0);
        assert_eq!(place(&store, -1i32 as u32 as u64, 2, 2), None);
        assert_eq!(place(&Store::default(), 1 << 20, 1 << 20, 1), None, "too large");
        assert_eq!(place(&Store { row_length: 1 << 28, skip_rows: 1 << 28, ..store }, 3, 1, 1).map(|p| p.bytes()), Some(9), "far away, not long");
        assert_eq!(place(&Store { row_length: u32::MAX, skip_rows: u32::MAX, ..store }, 3, 1, 1), None, "past every address");
        let nothing = place(&Store { row_length: i32::MAX as u32, ..store }, 0, i32::MAX as u32 as u64, 1).unwrap();
        assert_eq!((nothing.bytes(), nothing.rows().next()), (0, None));
        // A flat picture has no images to skip.
        let flat = picture(o::glTexImage2D, &[0, 0, 0, 3, 2, 0, 0x1907, u64::from(UBYTE), 0]).unwrap().0;
        assert_eq!(flat.place(&store).unwrap().start, 15 + 6);
    }

    #[test]
    fn a_value_not_allowed_changes_nothing() {
        let mut s = Store::default();
        for (name, v) in [(0x0CF5, 3), (0x0CF2, -1), (0, 9), (0x0D05, 8), (0x93A4, 1)] { s.set(&UNPACK, name, v); }
        for (name, v) in [(0x0CF5, 1), (0x0CF2, 7), (0, 9)] { s.set(&PACK, name, v); }
        assert_eq!(s, Store::default(), "nor does the other direction's");
        for (name, v) in [(0x0CF5, 8), (0x806D, 2), (0x806E, 7)] { s.set(&UNPACK, name, v); }
        assert_eq!(s, Store { alignment: 8, skip_images: 2, image_height: 7, ..Store::default() });
    }
}
