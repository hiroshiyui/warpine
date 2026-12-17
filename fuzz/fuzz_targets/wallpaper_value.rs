// SPDX-License-Identifier: GPL-3.0-or-later
//! Wallpapers (src/loader/wallpaper_codec.rs, ADR-0208): a
//! WRP_PP_BACKGROUNDIMAGE value is a program's, and the picture it names
//! (a PNG or a .BMP) any file on its drives. The input is a value, its
//! path's NUL ending it, then a picture, decoded and laid out over a small
//! window in the value's mode.
#![no_main]

use libfuzzer_sys::fuzz_target;

/// What the codecs take from the rest of Warpine (src/loader/constants.rs,
/// src/gui/surface.rs): the same items, with the same values. Both are
/// included at the root, so their `super::` is the root too.
mod constants {
    pub const BCA_UNCOMP: u32 = 0;
    pub const BCA_RLE8: u32 = 1;
    pub const BCA_RLE4: u32 = 2;
    pub const BCA_RLE24: u32 = 4;
    pub const BFT_BMAP: u16 = 0x4d42;
    pub const BFT_BITMAPARRAY: u16 = 0x4142;
}
mod gui {
    pub mod surface {
        pub const MAX_SURFACE_DIM: u32 = 8192;
    }
}

#[path = "../../src/loader/bitmap_codec.rs"]
#[allow(dead_code)]
mod bitmap_codec;
#[path = "../../src/loader/wallpaper_codec.rs"]
#[allow(dead_code)]
mod wallpaper_codec;

/// Pictures of more pels are decoded but not laid out, to keep runs fast.
const MAX_LAID_OUT_PELS: u64 = 1 << 16;

fuzz_target!(|data: &[u8]| {
    use wallpaper_codec::{decode_picture, encode_value, layout, parse_value, WRP_BG_NORMAL};
    let spec = parse_value(data);
    if let Some(s) = &spec {
        assert_eq!(parse_value(&encode_value(s)).as_ref(), Some(s), "a value round-trips");
    }
    let picture_at = data.iter().skip(8).position(|&b| b == 0).map_or(data.len(), |p| p + 9).min(data.len());
    if let Some(pic) = decode_picture(&data[picture_at..]) {
        assert_eq!(pic.argb.len(), pic.w as usize * pic.h as usize);
        if u64::from(pic.w) * u64::from(pic.h) <= MAX_LAID_OUT_PELS {
            let (mode, scale) = spec.map_or((WRP_BG_NORMAL, 1), |s| (s.mode, s.scale));
            let laid = layout(&pic, mode, scale, 37, 23).expect("a small window");
            assert_eq!(laid.len(), 37 * 23);
        }
    }
});
