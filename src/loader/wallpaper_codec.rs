// SPDX-License-Identifier: GPL-3.0-or-later
//
// Wallpapers behind controls (ADR-0208): the value of the presentation
// parameter WRP_PP_BACKGROUNDIMAGE, the pictures it names (PNG, or an
// OS/2 / Windows .BMP through bitmap_codec.rs), and a picture laid out over
// a window by the folder Background page's modes. Pure functions over
// byte slices, so the fuzz target `wallpaper_value` includes this file
// alone with the codec (fuzz/, ADR-0112); pm_wallpaper.rs reads the files
// and draws.
//
// The value (Warpine's own layout, unverified; WRPBACKGROUND in
// <os2/warpine.h>):
//
//   ULONG ulMode    WRP_BG_NORMAL 0 (in the middle), WRP_BG_TILED 1,
//                   WRP_BG_SCALED 2 (the picture stretched to 1 / ulScale of
//                   the window and tiled), WRP_BG_FILL 3 (Warpine's own:
//                   scaled keeping its shape to cover the window, in the
//                   middle; the parts past the window are not shown)
//   ULONG ulScale   1 to WRP_BG_MAX_SCALE (0 is 1), for WRP_BG_SCALED
//   CHAR  szFile[]  the picture's OS/2 path, NUL-terminated, at most
//                   CCHMAXPATH bytes with its NUL
//
// The modes 0 to 2 are the values of Warp 4's wpSetFldrBackground
// (BACKGROUND_NORMAL_IMAGE, BACKGROUND_TILED_IMAGE,
// BACKGROUND_SCALED_IMAGE, wpfolder.idl).

use super::bitmap_codec::{bitmap_resource_parts, decode_rows_each};

/// A picture in the middle, not scaled (any other mode is read as it).
#[cfg_attr(not(test), allow(dead_code))]
pub const WRP_BG_NORMAL: u32 = 0;
/// A picture repeated from the window's top-left corner.
pub const WRP_BG_TILED: u32 = 1;
/// A picture stretched to 1 / scale of the window, repeated.
pub const WRP_BG_SCALED: u32 = 2;
/// A picture scaled keeping its shape to cover the window, in the middle.
pub const WRP_BG_FILL: u32 = 3;
/// The largest scale of `WRP_BG_SCALED`.
pub const WRP_BG_MAX_SCALE: u32 = 16;
/// The longest path with its NUL (OS/2's CCHMAXPATH).
pub const MAX_PATH_BYTES: usize = 260;
/// Bytes before the path.
const FIXED_LEN: usize = 8;
/// The largest picture decoded, in pels (a 4K screen's).
pub const MAX_PICTURE_PELS: u64 = 3840 * 2160;
/// The largest side of a picture.
pub const MAX_PICTURE_SIDE: u32 = 8192;
/// The largest window a picture is laid out over, in pels.
pub const MAX_LAYOUT_PELS: u64 = 8192 * 4096;

/// A WRP_PP_BACKGROUNDIMAGE value.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WallpaperSpec {
    pub mode: u32,
    pub scale: u32,
    /// The path's bytes, in the program's codepage (without the NUL).
    pub path: Vec<u8>,
}

/// The value read from `v`: `None` unless its mode is known, its scale at
/// most WRP_BG_MAX_SCALE, and its path non-empty, NUL-terminated within
/// MAX_PATH_BYTES and printable.
pub fn parse_value(v: &[u8]) -> Option<WallpaperSpec> {
    let mode = u32::from_le_bytes(v.get(0..4)?.try_into().ok()?);
    let scale = u32::from_le_bytes(v.get(4..8)?.try_into().ok()?);
    if mode > WRP_BG_FILL || scale > WRP_BG_MAX_SCALE { return None; }
    let rest = &v[FIXED_LEN..];
    let end = rest.iter().take(MAX_PATH_BYTES).position(|&b| b == 0)?;
    let path = &rest[..end];
    if path.is_empty() || path.iter().any(|&b| b < 0x20) { return None; }
    Some(WallpaperSpec { mode, scale: scale.max(1), path: path.to_vec() })
}

/// The value of `spec`, its path cut to MAX_PATH_BYTES with its NUL.
pub fn encode_value(spec: &WallpaperSpec) -> Vec<u8> {
    let mut v = Vec::with_capacity(FIXED_LEN + spec.path.len() + 1);
    v.extend(spec.mode.to_le_bytes());
    v.extend(spec.scale.to_le_bytes());
    v.extend(spec.path.iter().take(MAX_PATH_BYTES - 1));
    v.push(0);
    v
}

/// A decoded picture: `w` × `h` pels, 0xAARRGGBB, the bottom row first.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub argb: Vec<u32>,
}

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// The picture in `bytes`: a PNG, or a .BMP (`BM` / `BA`); `None` for
/// anything else, or a picture over MAX_PICTURE_PELS or MAX_PICTURE_SIDE.
pub fn decode_picture(bytes: &[u8]) -> Option<Picture> {
    if bytes.starts_with(PNG_SIGNATURE) { decode_png(bytes) } else { decode_bmp(bytes) }
}

fn fits(w: u32, h: u32) -> bool {
    w > 0 && h > 0 && w <= MAX_PICTURE_SIDE && h <= MAX_PICTURE_SIDE && u64::from(w) * u64::from(h) <= MAX_PICTURE_PELS
}

fn decode_png(bytes: &[u8]) -> Option<Picture> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    // The size is checked before the buffer is made.
    let (w, h) = (reader.info().width, reader.info().height);
    if !fits(w, h) { return None; }
    let mut buf = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut buf).ok()?;
    let data = &buf[..frame.buffer_size()];
    let (w, h) = (frame.width, frame.height);
    let channels = match frame.color_type {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb => 3,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Grayscale => 1,
        png::ColorType::Indexed => return None,
    };
    let row = w as usize * channels;
    if data.len() < row * h as usize { return None; }
    let mut argb = Vec::with_capacity(w as usize * h as usize);
    // PNG rows run from the top; the picture's from the bottom.
    for y in (0..h as usize).rev() {
        for p in data[y * row..(y + 1) * row].chunks_exact(channels) {
            let (r, g, b, a) = match channels {
                4 => (p[0], p[1], p[2], p[3]),
                3 => (p[0], p[1], p[2], 0xFF),
                2 => (p[0], p[0], p[0], p[1]),
                _ => (p[0], p[0], p[0], 0xFF),
            };
            argb.push(u32::from(a) << 24 | u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b));
        }
    }
    Some(Picture { w, h, argb })
}

fn decode_bmp(bytes: &[u8]) -> Option<Picture> {
    let (fmt, data) = bitmap_resource_parts(bytes)?;
    if !fits(fmt.cx, fmt.cy) { return None; }
    let (w, h) = (fmt.cx, fmt.cy);
    let mut argb = vec![0xFF00_0000; w as usize * h as usize];
    let mut rows = 0;
    decode_rows_each(&fmt, data, h, |y, row| {
        rows += 1;
        let Some(line) = argb.get_mut(y * w as usize..(y + 1) * w as usize) else { return };
        for (d, s) in line.iter_mut().zip(row) {
            if let Some(s) = s { *d = 0xFF00_0000 | (s & 0x00FF_FFFF); }
        }
    });
    (rows > 0).then_some(Picture { w, h, argb })
}

/// The pel of `pic` at real position `(x, y)` (pels, bottom-left origin),
/// sampled between its four neighbours.
fn sample(pic: &Picture, x: f32, y: f32) -> u32 {
    let (w, h) = (pic.w as i64, pic.h as i64);
    let (x, y) = ((x - 0.5).clamp(0.0, (w - 1) as f32), (y - 0.5).clamp(0.0, (h - 1) as f32));
    let (x0, y0) = (x as i64, y as i64);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let at = |x: i64, y: i64| pic.argb[(y * w + x) as usize];
    let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
    let mut out = 0;
    for shift in [0, 8, 16, 24] {
        let ch = |p: u32| ((p >> shift) & 0xFF) as f32;
        let top = ch(a) + (ch(b) - ch(a)) * fx;
        let bottom = ch(c) + (ch(d) - ch(c)) * fx;
        let v = (top + (bottom - top) * fy).round().clamp(0.0, 255.0) as u32;
        out |= v << shift;
    }
    out
}

/// `pic` laid out over a window of `cw` × `ch` pels by `mode` and `scale`:
/// `cw` × `ch` pels, 0xAARRGGBB, the bottom row first, alpha 0 where the
/// picture does not reach. `None` for an empty window or one over
/// MAX_LAYOUT_PELS.
pub fn layout(pic: &Picture, mode: u32, scale: u32, cw: u32, ch: u32) -> Option<Vec<u32>> {
    if cw == 0 || ch == 0 || u64::from(cw) * u64::from(ch) > MAX_LAYOUT_PELS || pic.w == 0 || pic.h == 0 {
        return None;
    }
    let (pw, ph) = (pic.w as i64, pic.h as i64);
    let (w, h) = (cw as i64, ch as i64);
    let mut out = vec![0u32; (w * h) as usize];
    match mode {
        WRP_BG_TILED => {
            // From the top-left corner: the window's top row is the
            // picture's top row.
            for y in 0..h {
                let sy = (ph - 1 - (h - 1 - y) % ph) as usize;
                for x in 0..w {
                    out[(y * w + x) as usize] = pic.argb[sy * pw as usize + (x % pw) as usize];
                }
            }
        }
        WRP_BG_SCALED | WRP_BG_FILL => {
            let scale = scale.clamp(1, WRP_BG_MAX_SCALE) as f32;
            // The size of one copy of the picture, in window pels.
            let (tw, th) = if mode == WRP_BG_SCALED {
                ((w as f32 / scale).max(1.0), (h as f32 / scale).max(1.0))
            } else {
                let k = (w as f32 / pw as f32).max(h as f32 / ph as f32);
                (pw as f32 * k, ph as f32 * k)
            };
            // Where the copy starts: the top-left corner for tiles, the
            // middle for the one that covers.
            let (ox, oy) = if mode == WRP_BG_FILL { ((w as f32 - tw) / 2.0, (h as f32 - th) / 2.0) } else { (0.0, h as f32 - th) };
            for y in 0..h {
                let mut ty = (y as f32 + 0.5 - oy).rem_euclid(th);
                if mode == WRP_BG_FILL { ty = (y as f32 + 0.5 - oy).clamp(0.0, th); }
                for x in 0..w {
                    let tx = if mode == WRP_BG_FILL { (x as f32 + 0.5 - ox).clamp(0.0, tw) } else { (x as f32 + 0.5).rem_euclid(tw) };
                    out[(y * w + x) as usize] = sample(pic, tx * pw as f32 / tw, ty * ph as f32 / th);
                }
            }
        }
        _ => {
            // In the middle, as it is.
            let (ox, oy) = ((w - pw) / 2, (h - ph) / 2);
            for y in 0..h {
                let sy = y - oy;
                if sy < 0 || sy >= ph { continue; }
                for x in 0..w {
                    let sx = x - ox;
                    if sx < 0 || sx >= pw { continue; }
                    out[(y * w + x) as usize] = pic.argb[(sy * pw + sx) as usize];
                }
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(mode: u32, scale: u32, path: &str) -> WallpaperSpec {
        WallpaperSpec { mode, scale, path: path.as_bytes().to_vec() }
    }

    #[test]
    fn a_value_round_trips_and_bad_ones_are_refused() {
        let s = spec(WRP_BG_TILED, 2, "C:\\WARPINE\\WALLPAPERS\\wallpaper-07.png");
        assert_eq!(parse_value(&encode_value(&s)), Some(s));
        let mut v = encode_value(&spec(WRP_BG_FILL + 1, 1, "C:\\X.BMP"));
        assert_eq!(parse_value(&v), None, "unknown mode");
        v[0] = 0;
        v[4] = (WRP_BG_MAX_SCALE + 1) as u8;
        assert_eq!(parse_value(&v), None, "scale too large");
        assert_eq!(parse_value(&encode_value(&spec(0, 0, ""))), None, "empty path");
        assert_eq!(parse_value(&[0; 7]), None, "short");
        // Bytes of a codepage round-trip as they are (fuzzing, 2026-12-17).
        let high = WallpaperSpec { mode: 0, scale: 1, path: vec![0xDC; MAX_PATH_BYTES - 1] };
        assert_eq!(parse_value(&encode_value(&high)), Some(high));
        let mut no_nul = encode_value(&spec(0, 1, "C:\\X.BMP"));
        no_nul.pop();
        assert_eq!(parse_value(&no_nul), None, "no NUL");
        assert_eq!(parse_value(&encode_value(&spec(0, 0, "C:\\X.BMP"))).map(|s| s.scale), Some(1), "0 is 1");
    }

    fn png_of(w: u32, h: u32, rgb: &[[u8; 3]]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut e = png::Encoder::new(&mut out, w, h);
            e.set_color(png::ColorType::Rgb);
            e.set_depth(png::BitDepth::Eight);
            let mut wr = e.write_header().unwrap();
            wr.write_image_data(&rgb.iter().flatten().copied().collect::<Vec<u8>>()).unwrap();
        }
        out
    }

    #[test]
    fn a_png_is_decoded_bottom_row_first() {
        // Top row red, bottom row blue.
        let png = png_of(1, 2, &[[255, 0, 0], [0, 0, 255]]);
        let pic = decode_picture(&png).expect("decoded");
        assert_eq!((pic.w, pic.h), (1, 2));
        assert_eq!(pic.argb, vec![0xFF00_00FF, 0xFFFF_0000]);
    }

    #[test]
    fn a_bmp_is_decoded() {
        // A 24-bit 2 × 1 BITMAPFILEHEADER + BITMAPINFOHEADER (40) file.
        let mut b = vec![b'B', b'M'];
        b.extend(62u32.to_le_bytes()); // size
        b.extend([0, 0, 0, 0]);
        b.extend(54u32.to_le_bytes()); // offset of the bits
        b.extend(40u32.to_le_bytes());
        b.extend(2u32.to_le_bytes());
        b.extend(1u32.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(24u16.to_le_bytes());
        b.extend([0; 24]);
        b.extend([0, 0, 255, 0, 255, 0, 0, 0]); // red, green, padding
        let pic = decode_picture(&b).expect("decoded");
        assert_eq!(pic.argb, vec![0xFFFF_0000, 0xFF00_FF00]);
    }

    /// A 2 × 1 file with a Windows header of `len` bytes, `bits` per pel,
    /// `compression` and the colour masks `masks`, then the pels `pels`.
    fn windows_bmp(len: u32, bits: u16, compression: u32, masks: [u32; 3], pels: &[u8]) -> Vec<u8> {
        let off = 14 + len;
        let mut b = vec![b'B', b'M'];
        b.extend((off + pels.len() as u32).to_le_bytes());
        b.extend([0, 0, 0, 0]);
        b.extend(off.to_le_bytes());
        b.extend(len.to_le_bytes());
        b.extend(2u32.to_le_bytes());
        b.extend(1u32.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(bits.to_le_bytes());
        b.extend(compression.to_le_bytes());
        b.extend([0; 20]);
        for m in masks { b.extend(m.to_le_bytes()); }
        b.resize(14 + len as usize, 0);
        b.extend(pels);
        b
    }

    /// Round nine S1: a `.BMP` with a Windows V4 (108) or V5 (124) header,
    /// its 32-bit pels uncompressed or laid out by the plain masks; other
    /// masks, and Windows' JPEG and PNG pels, are refused.
    #[test]
    fn a_bmp_with_a_windows_v4_or_v5_header_is_decoded() {
        let plain = [0x00FF_0000, 0x0000_FF00, 0x0000_00FF];
        let rgb24 = [0, 0, 255, 0, 255, 0, 0, 0]; // red, green, padding
        let rgb32 = [0, 0, 255, 0, 0, 255, 0, 0];
        for (len, bits, compression, pels) in [(108, 24, 0, &rgb24[..]), (124, 24, 0, &rgb24[..]),
                                               (124, 32, 3, &rgb32[..]), (108, 32, 0, &rgb32[..])] {
            let pic = decode_picture(&windows_bmp(len, bits, compression, plain, pels));
            assert_eq!(pic.map(|p| p.argb), Some(vec![0xFFFF_0000, 0xFF00_FF00]), "{len} {bits} {compression}");
        }
        assert!(decode_picture(&windows_bmp(124, 32, 3, [0xFF, 0xFF00, 0xFF_0000], &rgb32)).is_none(), "other masks");
        assert!(decode_picture(&windows_bmp(124, 24, 4, plain, &rgb24)).is_none(), "BI_JPEG, not RLE24");
        assert!(decode_picture(&windows_bmp(100, 24, 0, plain, &rgb24)).is_none(), "no such header");
    }

    #[test]
    fn large_and_unknown_pictures_are_refused() {
        assert_eq!(decode_picture(b"not a picture"), None);
        // A PNG header claiming 10000 × 10000: refused before any buffer.
        let mut big = png_of(1, 1, &[[0, 0, 0]]);
        big[16..20].copy_from_slice(&10000u32.to_be_bytes());
        big[20..24].copy_from_slice(&10000u32.to_be_bytes());
        assert_eq!(decode_picture(&big), None);
    }

    fn pic(w: u32, h: u32) -> Picture {
        Picture { w, h, argb: (0..w * h).map(|i| 0xFF00_0000 | i).collect() }
    }

    #[test]
    fn normal_is_in_the_middle_and_leaves_the_rest_clear() {
        let out = layout(&pic(2, 2), WRP_BG_NORMAL, 1, 4, 4).unwrap();
        assert_eq!(out[0], 0, "outside");
        assert_eq!(out[5], 0xFF00_0000, "the picture's first pel at (1, 1)");
        assert_eq!(out[10], 0xFF00_0003);
    }

    #[test]
    fn tiles_start_at_the_top_left() {
        let out = layout(&pic(2, 2), WRP_BG_TILED, 1, 3, 3).unwrap();
        // The window's top row (y = 2) is the picture's top row (y = 1).
        assert_eq!(&out[6..9], &[0xFF00_0002, 0xFF00_0003, 0xFF00_0002]);
    }

    #[test]
    fn fill_covers_the_window() {
        let out = layout(&pic(4, 2), WRP_BG_FILL, 1, 4, 4).unwrap();
        assert!(out.iter().all(|&p| p >> 24 == 0xFF), "every pel covered");
        let scaled = layout(&pic(2, 2), WRP_BG_SCALED, 2, 4, 4).unwrap();
        assert!(scaled.iter().all(|&p| p >> 24 == 0xFF));
        assert_eq!(layout(&pic(2, 2), WRP_BG_SCALED, 1, 0, 4), None);
    }
}
