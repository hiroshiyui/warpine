// SPDX-License-Identifier: GPL-3.0-or-later

//! Warpine's icon library (ADR-0164): every icon of KDE's Breeze Icons
//! (LGPL-3.0-or-later), by its Breeze name, at 16 and 32 pels.
//!
//! `assets/src/breeze_library.py` renders the pinned Breeze Icons into
//! `assets/icons/breeze.pack`, embedded here: a sorted name table (Breeze's
//! alias names included, each naming its icon's images) and the PNGs. An
//! icon is decoded when asked for. A second pack, `breeze-svg.pack`, holds
//! the icons' SVG sources: at a display scale an icon this library gives
//! carries a render of it at its size times the scale, made on demand with
//! `resvg` and kept in a cache (ADR-0177). Warpine's own code takes icons from here
//! by name, and so do Warpine's applications, through `WrpLoadIcon`
//! (`warpine_api.rs`). The system icons (`SPTR_*`) stay `assets.rs`'s.

use super::assets::decode_rgba;

/// The pack (`breeze_library.py` describes its format).
static PACK: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icons/breeze.pack"));
/// The sources pack (`breeze_library.py … --svg`).
static SVG_PACK: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icons/breeze-svg.pack"));

const MAGIC: &[u8; 8] = b"WRPICON1";
const HEADER: usize = 16;
const NAME_ENTRY: usize = 16;
const IMAGE_ENTRY: usize = 8;
/// The longest icon name looked up (Breeze's are far shorter).
pub const MAX_ICON_NAME: usize = 255;

/// The sizes the library holds, in pels.
pub const SMALL: u32 = 16;
pub const LARGE: u32 = 32;
/// The sizes `render` makes, in pixels.
pub const MIN_RENDER: u32 = 1;
pub const MAX_RENDER: u32 = 512;
/// The longest SVG source inflated (Breeze's are far shorter).
const MAX_SVG: usize = 1 << 20;
/// Renders kept per process; all are dropped when it is full.
const CACHE_RENDERS: usize = 256;
/// Small icons of a colour category come from a source of at least this
/// size (as `breeze_library.py`'s `COLOUR_SOURCE`).
const COLOUR_SOURCE: u32 = 32;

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

/// The sources pack: names, each with the sizes Breeze draws it at and
/// their deflated SVGs; every read bounds-checked.
struct SvgPack<'a> {
    data: &'a [u8],
    names: usize,
    sources: usize,
    svgs: usize,
}

const SVG_MAGIC: &[u8; 8] = b"WRPSVG01";
const SVG_HEADER: usize = 20;
const SVG_NAME_ENTRY: usize = 16;
const SVG_SOURCE_ENTRY: usize = 8;
const SVG_ENTRY: usize = 12;

impl<'a> SvgPack<'a> {
    fn open(data: &'a [u8]) -> Option<SvgPack<'a>> {
        if data.get(..8)? != SVG_MAGIC { return None; }
        let (names, sources, svgs) = (u32_at(data, 8)? as usize, u32_at(data, 12)? as usize, u32_at(data, 16)? as usize);
        let end = SVG_HEADER.checked_add(names.checked_mul(SVG_NAME_ENTRY)?)?
            .checked_add(sources.checked_mul(SVG_SOURCE_ENTRY)?)?.checked_add(svgs.checked_mul(SVG_ENTRY)?)?;
        (end <= data.len()).then_some(SvgPack { data, names, sources, svgs })
    }

    /// Name `i`: its bytes, its first source, how many, and whether it is
    /// of a colour category.
    fn entry(&self, i: usize) -> Option<(&'a [u8], usize, usize, bool)> {
        let at = SVG_HEADER + i * SVG_NAME_ENTRY;
        let (off, len) = (u32_at(self.data, at)? as usize, u32_at(self.data, at + 4)? as usize);
        let first = u32_at(self.data, at + 8)? as usize;
        let count = usize::from(u16::from_le_bytes(self.data.get(at + 12..at + 14)?.try_into().ok()?));
        let flags = u16::from_le_bytes(self.data.get(at + 14..at + 16)?.try_into().ok()?);
        Some((self.data.get(off..off.checked_add(len)?)?, first, count, flags & 1 != 0))
    }

    /// Source `i`: the size Breeze draws it at, and its SVG.
    fn source(&self, i: usize) -> Option<(u32, usize)> {
        if i >= self.sources { return None; }
        let at = SVG_HEADER + self.names * SVG_NAME_ENTRY + i * SVG_SOURCE_ENTRY;
        let size = u32::from(u16::from_le_bytes(self.data.get(at..at + 2)?.try_into().ok()?));
        Some((size, u32_at(self.data, at + 4)? as usize))
    }

    /// SVG `i`, inflated (at most [`MAX_SVG`] bytes).
    fn svg(&self, i: usize) -> Option<Vec<u8>> {
        if i >= self.svgs { return None; }
        let at = SVG_HEADER + self.names * SVG_NAME_ENTRY + self.sources * SVG_SOURCE_ENTRY + i * SVG_ENTRY;
        let (off, len) = (u32_at(self.data, at)? as usize, u32_at(self.data, at + 4)? as usize);
        let raw = u32_at(self.data, at + 8)? as usize;
        if raw > MAX_SVG { return None; }
        let deflated = self.data.get(off..off.checked_add(len)?)?;
        miniz_oxide::inflate::decompress_to_vec_with_limit(deflated, raw).ok().filter(|v| v.len() == raw)
    }

    /// The SVG to draw name `name` at `px` pixels from: the smallest size
    /// Breeze draws it at that is at least `px` (at least
    /// [`COLOUR_SOURCE`] for a colour category's), else its largest.
    fn source_for(&self, name: &[u8], px: u32) -> Option<usize> {
        let (mut lo, mut hi) = (0, self.names);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let (n, first, count, colour) = self.entry(mid)?;
            match n.cmp(name) {
                std::cmp::Ordering::Equal => {
                    let sizes: Vec<(u32, usize)> = (first..first.checked_add(count)?).map(|i| self.source(i)).collect::<Option<_>>()?;
                    let floor = if colour && sizes.iter().any(|&(s, _)| s >= COLOUR_SOURCE) { px.max(COLOUR_SOURCE) } else { px };
                    return sizes.iter().find(|&&(s, _)| s >= floor).or(sizes.last()).map(|&(_, svg)| svg);
                }
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
            }
        }
        None
    }
}

/// Renders by name and size.
type Renders = std::collections::HashMap<(String, u32), std::sync::Arc<super::surface::HostImage>>;

/// Renders made in this process.
static RENDERS: std::sync::Mutex<Option<Renders>> = std::sync::Mutex::new(None);

/// Icon `name` rendered from its SVG source at `px` × `px` pixels (ARGB,
/// top row first), for a display scale (ADR-0177); `None` for a name the
/// library lacks or a size outside 1 to 512. Kept in a cache.
pub fn render(name: &str, px: u32) -> Option<std::sync::Arc<super::surface::HostImage>> {
    if name.is_empty() || name.len() > MAX_ICON_NAME || !(MIN_RENDER..=MAX_RENDER).contains(&px) { return None; }
    let key = (name.to_string(), px);
    if let Some(hit) = RENDERS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|c| c.get(&key)) {
        return Some(hit.clone());
    }
    let image = std::sync::Arc::new(render_in(SVG_PACK, name, px)?);
    let mut cache = RENDERS.lock().unwrap_or_else(|e| e.into_inner());
    let cache = cache.get_or_insert_with(Default::default);
    if cache.len() >= CACHE_RENDERS { cache.clear(); }
    cache.insert(key, image.clone());
    Some(image)
}

fn render_in(data: &[u8], name: &str, px: u32) -> Option<super::surface::HostImage> {
    use resvg::{tiny_skia, usvg};
    let pack = SvgPack::open(data)?;
    let svg = pack.svg(pack.source_for(name.as_bytes(), px)?)?;
    // No image is loaded from anywhere (Breeze's icons have none): no file
    // is read for an `<image>`.
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        },
    };
    let tree = usvg::Tree::from_data(&svg, &usvg::Options::default(), &resolvers).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(px, px)?;
    let size = tree.size();
    let (sx, sy) = (px as f32 / size.width(), px as f32 / size.height());
    resvg::render(&tree, tiny_skia::Transform::from_scale(sx, sy), &mut pixmap.as_mut());
    let argb = pixmap.pixels().iter().map(|p| {
        let c = p.demultiply();
        u32::from(c.alpha()) << 24 | u32::from(c.red()) << 16 | u32::from(c.green()) << 8 | u32::from(c.blue())
    }).collect();
    Some(super::surface::HostImage { w: px, h: px, argb })
}

/// A pointer image of icon `icon` (hot spot in the middle), with a render
/// of `name` at its size times the session's scale when that is not 1
/// (ADR-0177), for `WrpLoadIcon` and a package's icon.
pub fn pointer_image(name: &str, icon: Icon) -> super::pointer::PointerImage {
    let n = icon.size;
    let dp = f64::from(super::scale::active_dp());
    let hi = ((dp - 1.0).abs() > 1e-3).then(|| (f64::from(n) * dp).round() as u32).and_then(|px| render(name, px));
    super::pointer::PointerImage { width: n, height: n, hot_x: n as i32 / 2, hot_y: n as i32 / 2, rgba: icon.rgba, hi }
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

    /// Every name has sources; icons render at any size, covering about
    /// what the 32-pel PNG does; renders are cached (ADR-0177).
    #[test]
    fn icons_render_on_demand_at_any_size() {
        let (small, svg) = (Pack::open(PACK).expect("opens"), SvgPack::open(SVG_PACK).expect("the sources pack opens"));
        assert_eq!(svg.names, small.names, "the same names");
        let mut last: &[u8] = b"";
        for i in (0..svg.names).step_by(41) {
            let (n, _, count, _) = svg.entry(i).expect("an entry");
            assert!(n > last && count > 0, "sorted, with sources, at {i}");
            last = n;
        }
        for name in ["folder", "folder-documents", "text-x-generic", "user-desktop", "edit-copy", "drive-harddisk"] {
            for px in [24, 48, 64, 128] {
                let hi = render(name, px).unwrap_or_else(|| panic!("{name} at {px}"));
                assert_eq!((hi.w, hi.h, hi.argb.len()), (px, px, (px * px) as usize));
            }
            // Reduced to 32 pels, it covers about what the 32-pel image does.
            let hi = render(name, 64).unwrap();
            let big = icon(name, 32).unwrap();
            let reduced = crate::gui::surface::resample_argb(&hi.argb, (64, 64), (32, 32));
            let opaque = |p: u32| p >> 24 > 0x80;
            let same = reduced.iter().zip(big.rgba.chunks(4)).filter(|&(&r, c)| opaque(r) == (c[3] > 0x80)).count();
            // (Breeze draws its sizes apart a little: 84% for user-desktop.)
            assert!(same * 100 >= 32 * 32 * 80, "{name}: {same} of 1024 agree on coverage");
            // The colours are Breeze's, not black: some pixel is coloured.
            assert!(hi.argb.iter().any(|&p| p >> 24 > 0x80 && p & 0xFF_FFFF != 0), "{name} is coloured");
        }
        assert!(std::sync::Arc::ptr_eq(&render("folder", 48).unwrap(), &render("folder", 48).unwrap()), "cached");
        assert!(render("no-such-icon", 64).is_none() && render("", 64).is_none());
        assert!(render("folder", 0).is_none() && render("folder", MAX_RENDER + 1).is_none());
        // A colour category's small render comes from a colour source.
        let (n, first, count, colour) = (0..svg.names).map(|i| svg.entry(i).unwrap()).find(|e| e.0 == b"folder").unwrap();
        assert!(colour && count > 0);
        let chosen = svg.source_for(n, 20).unwrap();
        let size = (first..first + count).map(|i| svg.source(i).unwrap()).find(|&(_, s)| s == chosen).unwrap().0;
        assert!(size >= COLOUR_SOURCE, "folder at 20 from a {size}-pel source");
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
        assert!(render_in(&one, "a", 32).is_none());
        let mut svg = b"WRPSVG01".to_vec();
        svg.extend(u32::MAX.to_le_bytes());
        svg.extend([0; 8]);
        assert!(SvgPack::open(&svg).is_none(), "a sources pack with counts past the end");
    }
}
