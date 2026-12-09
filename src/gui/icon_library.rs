// SPDX-License-Identifier: GPL-3.0-or-later

//! Warpine's icon library (ADR-0164): every icon of KDE's Breeze Icons
//! (LGPL-3.0-or-later), by its Breeze name, at 16 and 32 pels.
//!
//! `assets/src/breeze_library.py` renders the pinned Breeze Icons into
//! `assets/icons/breeze.pack`, embedded here: a sorted name table (Breeze's
//! alias names included, each naming its icon's images) and the PNGs. An
//! icon is decoded when asked for. A second pack, `breeze-64.pack`, holds
//! each icon at 64 pels (the same format, one image a name): an icon this
//! library gives carries it, drawn in its place at a display scale (HiDPI,
//! ADR-0164 addendum). Warpine's own code takes icons from here
//! by name, and so do Warpine's applications, through `WrpLoadIcon`
//! (`warpine_api.rs`). The system icons (`SPTR_*`) stay `assets.rs`'s.

use super::assets::decode_rgba;

/// The pack (`breeze_library.py` describes its format).
static PACK: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icons/breeze.pack"));
/// The 64-pel pack (`breeze_library.py … 64`).
static HOST_PACK: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icons/breeze-64.pack"));

const MAGIC: &[u8; 8] = b"WRPICON1";
const HEADER: usize = 16;
const NAME_ENTRY: usize = 16;
const IMAGE_ENTRY: usize = 8;
/// The longest icon name looked up (Breeze's are far shorter).
pub const MAX_ICON_NAME: usize = 255;

/// The sizes the library holds, in pels.
pub const SMALL: u32 = 16;
pub const LARGE: u32 = 32;
/// The size of the renders drawn at a display scale.
pub const HOST: u32 = 64;

/// The size served for a request of `cx` pels: 16 up to 24, else 32; 0
/// means the system's icon size, 32 (TODO(unverified): Warpine's rule).
pub fn served_size(cx: u32) -> u32 {
    if cx != 0 && cx <= 24 { SMALL } else { LARGE }
}

/// An icon: `size` × `size` pels, RGBA, top row first.
#[derive(Debug, Clone, PartialEq)]
pub struct Icon {
    pub size: u32,
    pub rgba: Vec<u8>,
}

/// A view of a pack, every read bounds-checked.
struct Pack<'a> {
    data: &'a [u8],
    names: usize,
    images: usize,
}

impl<'a> Pack<'a> {
    fn open(data: &'a [u8]) -> Option<Pack<'a>> {
        if data.get(..8)? != MAGIC { return None; }
        let (names, images) = (u32_at(data, 8)? as usize, u32_at(data, 12)? as usize);
        let end = HEADER.checked_add(names.checked_mul(NAME_ENTRY)?)?.checked_add(images.checked_mul(IMAGE_ENTRY)?)?;
        (end <= data.len()).then_some(Pack { data, names, images })
    }

    /// Name `i` and its two images.
    fn entry(&self, i: usize) -> Option<(&'a [u8], u32, u32)> {
        let at = HEADER + i * NAME_ENTRY;
        let (off, len) = (u32_at(self.data, at)? as usize, u32_at(self.data, at + 4)? as usize);
        Some((self.data.get(off..off.checked_add(len)?)?, u32_at(self.data, at + 8)?, u32_at(self.data, at + 12)?))
    }

    /// Image `i`'s PNG.
    fn image(&self, i: u32) -> Option<&'a [u8]> {
        let i = i as usize;
        if i >= self.images { return None; }
        let at = HEADER + self.names * NAME_ENTRY + i * IMAGE_ENTRY;
        let (off, len) = (u32_at(self.data, at)? as usize, u32_at(self.data, at + 4)? as usize);
        self.data.get(off..off.checked_add(len)?)
    }

    /// The images of icon `name` (16 and 32 pels), by binary search.
    fn find(&self, name: &[u8]) -> Option<(u32, u32)> {
        let (mut lo, mut hi) = (0, self.names);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let (n, small, large) = self.entry(mid)?;
            match n.cmp(name) {
                std::cmp::Ordering::Equal => return Some((small, large)),
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
            }
        }
        None
    }
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// Icon `name` (a Breeze name such as `folder-documents`) at the size
/// [`served_size`] gives for `cx`; `None` for a name the library lacks.
pub fn icon(name: &str, cx: u32) -> Option<Icon> {
    icon_in(PACK, name, cx)
}

fn icon_in(data: &[u8], name: &str, cx: u32) -> Option<Icon> {
    if name.is_empty() || name.len() > MAX_ICON_NAME { return None; }
    let pack = Pack::open(data)?;
    let (small, large) = pack.find(name.as_bytes())?;
    let size = served_size(cx);
    let (w, h, rgba) = decode_rgba(pack.image(if size == SMALL { small } else { large })?)?;
    (w == size && h == size).then_some(Icon { size, rgba })
}

/// Icon `name` at [`HOST`] pels, for a display scale (HiDPI step 5);
/// `None` for a name the library lacks.
pub fn host_image(name: &str) -> Option<std::sync::Arc<super::surface::HostImage>> {
    host_image_in(HOST_PACK, name)
}

fn host_image_in(data: &[u8], name: &str) -> Option<std::sync::Arc<super::surface::HostImage>> {
    if name.is_empty() || name.len() > MAX_ICON_NAME { return None; }
    let pack = Pack::open(data)?;
    let (image, _) = pack.find(name.as_bytes())?;
    let (w, h, rgba) = decode_rgba(pack.image(image)?)?;
    (w == HOST && h == HOST).then(|| std::sync::Arc::new(super::surface::HostImage { w, h, argb: super::assets::rgba_to_argb(&rgba) }))
}

/// A pointer image of icon `icon` (hot spot in the middle) with its
/// 64-pel render `name`'s, for `WrpLoadIcon` and a package's icon.
pub fn pointer_image(name: &str, icon: Icon) -> super::pointer::PointerImage {
    let n = icon.size;
    super::pointer::PointerImage { width: n, height: n, hot_x: n as i32 / 2, hot_y: n as i32 / 2, rgba: icon.rgba,
                                   hi: host_image(name) }
}

/// How many names the library has.
pub fn len() -> usize {
    Pack::open(PACK).map_or(0, |p| p.names)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The embedded pack opens, its names are sorted and every image
    /// decodes at its size.
    #[test]
    fn the_pack_holds_breeze_icons_sorted_and_decodable() {
        let pack = Pack::open(PACK).expect("the pack opens");
        assert!(pack.names > 5000, "every Breeze name: {}", pack.names);
        let mut last: &[u8] = b"";
        for i in 0..pack.names {
            let (n, small, large) = pack.entry(i).expect("an entry");
            assert!(n > last, "sorted at {i}");
            last = n;
            assert!(pack.image(small).is_some() && pack.image(large).is_some());
        }
        for i in (0..pack.images as u32).step_by(97) {
            let (w, h, _) = decode_rgba(pack.image(i).unwrap()).expect("decodes");
            assert!(w == h && (w == SMALL || w == LARGE), "image {i}: {w}x{h}");
        }
    }

    /// Icons by name, aliases too, at the size asked for.
    #[test]
    fn icons_are_found_by_name_at_both_sizes() {
        for name in ["folder", "folder-documents", "drive-harddisk", "text-x-generic", "edit-copy", "user-desktop"] {
            let big = icon(name, 0).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(big.size, 32);
            assert_eq!(big.rgba.len(), 32 * 32 * 4);
            assert_eq!(icon(name, 16).unwrap().size, 16, "{name}");
            assert!(big.rgba.chunks(4).any(|p| p[3] > 0), "{name} is not empty");
        }
        assert_eq!(icon("folder", 24).unwrap().size, 16);
        assert_eq!(icon("folder", 25).unwrap().size, 32);
        assert!(icon("no-such-icon", 32).is_none());
        assert!(icon("", 32).is_none());
        assert!(icon(&"x".repeat(MAX_ICON_NAME + 1), 32).is_none());
    }

    /// The 64-pel pack has the same names, each one image at 64 pels, and
    /// an icon's render shows the same picture as its 32-pel image.
    #[test]
    fn every_icon_has_a_64_pel_render() {
        let (small, host) = (Pack::open(PACK).expect("opens"), Pack::open(HOST_PACK).expect("the 64-pel pack opens"));
        assert_eq!(host.names, small.names, "the same names");
        for i in (0..host.names).step_by(53) {
            let (n, a, b) = host.entry(i).expect("an entry");
            assert_eq!(n, small.entry(i).unwrap().0);
            assert_eq!(a, b, "one image a name");
        }
        for name in ["folder", "folder-documents", "text-x-generic", "user-desktop", "edit-copy"] {
            let hi = host_image(name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!((hi.w, hi.h), (HOST, HOST));
            // Reduced to 32 pels, it covers about what the 32-pel image does.
            let big = icon(name, 32).unwrap();
            let reduced = crate::gui::surface::resample_argb(&hi.argb, (64, 64), (32, 32));
            let opaque = |p: u32| p >> 24 > 0x80;
            let same = reduced.iter().zip(big.rgba.chunks(4)).filter(|&(&r, c)| opaque(r) == (c[3] > 0x80)).count();
            // (Breeze draws its sizes apart a little: 84% for user-desktop.)
            assert!(same * 100 >= 32 * 32 * 80, "{name}: {same} of 1024 agree on coverage");
        }
        assert!(host_image("no-such-icon").is_none() && host_image("").is_none());
        let p = pointer_image("folder", icon("folder", 16).unwrap());
        assert_eq!((p.width, p.hot_x), (16, 8));
        assert!(p.hi.is_some(), "a mini icon carries the render too");
    }

    /// A damaged pack is refused, not read past its end.
    #[test]
    fn a_damaged_pack_is_refused() {
        assert!(Pack::open(b"").is_none());
        assert!(Pack::open(b"WRPICON1").is_none());
        let mut bad = b"WRPICON1".to_vec();
        bad.extend(u32::MAX.to_le_bytes());
        bad.extend(1u32.to_le_bytes());
        assert!(Pack::open(&bad).is_none(), "counts past the end");
        let mut one = b"WRPICON1".to_vec();
        one.extend(1u32.to_le_bytes());
        one.extend(0u32.to_le_bytes());
        one.extend([0xFF; NAME_ENTRY]);
        assert!(icon_in(&one, "a", 32).is_none(), "a name past the end");
        assert!(host_image_in(&one, "a").is_none());
    }
}
