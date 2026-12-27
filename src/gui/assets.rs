// SPDX-License-Identifier: GPL-3.0-or-later
//
// The default assets pack (ADR-0141, ADR-0147): KDE's Breeze icons and
// pointers (LGPL-3.0-or-later) and Warpine's own alarm sounds (CC-BY-SA
// 4.0), embedded in the binary from `assets/` (`assets/README.md`).
//
// Each icon is a 32 × 32 PNG whose pels are opaque or transparent, decoded
// once, at its first use, into the icon pels the loader draws (`0xRRGGBB`,
// `None` transparent, top row first). Each pointer is a 32 × 32 PNG with
// its alpha, decoded once into the image the host cursor shows, its hot
// spot from the manifest. Each alarm is a WAV read once by the WAV reader
// MMPM/2 uses. Only these embedded files reach the decoders.

use std::sync::{Arc, OnceLock};

use super::audio::PcmSpec;
use super::pointer::{PointerImage, SystemPointer};
use super::surface::HostImage;

use crate::loader::constants::{
    SPTR_APPICON, SPTR_FILE, SPTR_FOLDER, SPTR_ICONERROR, SPTR_ICONINFORMATION, SPTR_ICONQUESTION,
    SPTR_ICONWARNING, SPTR_MULTFILE, SPTR_PROGRAM, WA_ERROR, WA_NOTE, WA_WARNING,
};

/// An icon's width and height in pels.
pub const ICON_SIZE: u32 = 32;
/// The lowest alpha drawn as opaque.
const OPAQUE_ALPHA: u8 = 0x80;

macro_rules! asset {
    ($file:literal) => {
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/", $file))
    };
}

/// The manifest: each system icon's `SPTR_*` and its file. The default
/// application icon is the program's.
static ICONS: [(u32, &[u8]); 9] = [
    (SPTR_ICONERROR, asset!("icons/error.png")),
    (SPTR_ICONINFORMATION, asset!("icons/information.png")),
    (SPTR_ICONQUESTION, asset!("icons/question.png")),
    (SPTR_ICONWARNING, asset!("icons/warning.png")),
    (SPTR_FILE, asset!("icons/file.png")),
    (SPTR_MULTFILE, asset!("icons/multfile.png")),
    (SPTR_FOLDER, asset!("icons/folder.png")),
    (SPTR_PROGRAM, asset!("icons/program.png")),
    (SPTR_APPICON, asset!("icons/program.png")),
];

/// The decoded icons, in the manifest's order (`None`: a file that did
/// not decode).
type Pels = Vec<Option<u32>>;
static DECODED: OnceLock<Vec<Option<Pels>>> = OnceLock::new();

/// The pels of system icon `sptr` (`ICON_SIZE`², top row first), or `None`
/// when the pack has no icon for it.
pub fn icon(sptr: u32) -> Option<&'static [Option<u32>]> {
    let at = ICONS.iter().position(|&(s, _)| s == sptr)?;
    let all = DECODED.get_or_init(|| ICONS.iter().map(|&(_, png)| icon_from_png(png)).collect());
    all[at].as_deref()
}

static DECODED_ARGB: OnceLock<Vec<Option<Vec<u32>>>> = OnceLock::new();

/// A mini icon's width and height in pels (`CV_MINI`, small views).
pub const MINI_ICON_SIZE: u32 = 16;
/// The 16 × 16 icons, in [`ICONS`]' order (ADR-0147 addendum).
static MINI_ICONS: [(u32, &[u8]); 9] = [
    (SPTR_ICONERROR, asset!("icons/16/error.png")),
    (SPTR_ICONINFORMATION, asset!("icons/16/information.png")),
    (SPTR_ICONQUESTION, asset!("icons/16/question.png")),
    (SPTR_ICONWARNING, asset!("icons/16/warning.png")),
    (SPTR_FILE, asset!("icons/16/file.png")),
    (SPTR_MULTFILE, asset!("icons/16/multfile.png")),
    (SPTR_FOLDER, asset!("icons/16/folder.png")),
    (SPTR_PROGRAM, asset!("icons/16/program.png")),
    (SPTR_APPICON, asset!("icons/16/program.png")),
];
static DECODED_MINI: OnceLock<Vec<Option<Vec<u32>>>> = OnceLock::new();

/// System icon `sptr` at 16 × 16 with its alpha (ARGB, top row first), for
/// small views; `None` when the pack has none.
pub fn mini_icon_argb(sptr: u32) -> Option<&'static [u32]> {
    let at = MINI_ICONS.iter().position(|&(s, _)| s == sptr)?;
    let all = DECODED_MINI.get_or_init(|| MINI_ICONS.iter().map(|&(_, png)| {
        let (w, h, rgba) = decode_rgba(png)?;
        (w == MINI_ICON_SIZE && h == MINI_ICON_SIZE).then(|| rgba_to_argb(&rgba))
    }).collect());
    all[at].as_deref()
}

/// System icon `sptr` with its alpha (ADR-0147 addendum): `ICON_SIZE`²
/// ARGB pels (alpha in the high byte, 0 transparent), top row first;
/// `None` when the pack has no icon for it.
pub fn icon_argb(sptr: u32) -> Option<&'static [u32]> {
    let at = ICONS.iter().position(|&(s, _)| s == sptr)?;
    let all = DECODED_ARGB.get_or_init(|| ICONS.iter().map(|&(_, png)| {
        let (w, h, rgba) = decode_rgba(png)?;
        (w == ICON_SIZE && h == ICON_SIZE).then(|| rgba_to_argb(&rgba))
    }).collect());
    all[at].as_deref()
}

/// The size of the system icons' larger renders (HiDPI step 5, ADR-0159).
pub const HOST_ICON_SIZE: u32 = 64;
/// The system icons at [`HOST_ICON_SIZE`], in [`ICONS`]' order: Breeze's
/// SVGs rendered larger (`assets/src/breeze.sh`).
static HOST_ICONS: [(u32, &[u8]); 9] = [
    (SPTR_ICONERROR, asset!("icons/64/error.png")),
    (SPTR_ICONINFORMATION, asset!("icons/64/information.png")),
    (SPTR_ICONQUESTION, asset!("icons/64/question.png")),
    (SPTR_ICONWARNING, asset!("icons/64/warning.png")),
    (SPTR_FILE, asset!("icons/64/file.png")),
    (SPTR_MULTFILE, asset!("icons/64/multfile.png")),
    (SPTR_FOLDER, asset!("icons/64/folder.png")),
    (SPTR_PROGRAM, asset!("icons/64/program.png")),
    (SPTR_APPICON, asset!("icons/64/program.png")),
];
static DECODED_HOST: OnceLock<Vec<Option<Arc<HostImage>>>> = OnceLock::new();

/// System icon `sptr` at [`HOST_ICON_SIZE`], drawn in its place by a
/// surface at a display scale (HiDPI step 5); `None` when the pack has
/// none.
pub fn icon_host_image(sptr: u32) -> Option<Arc<HostImage>> {
    let at = HOST_ICONS.iter().position(|&(s, _)| s == sptr)?;
    let all = DECODED_HOST.get_or_init(|| HOST_ICONS.iter().map(|&(_, png)| {
        let (w, h, rgba) = decode_rgba(png)?;
        (w == HOST_ICON_SIZE && h == HOST_ICON_SIZE).then(|| Arc::new(HostImage { w, h, argb: rgba_to_argb(&rgba) }))
    }).collect());
    all[at].clone()
}

/// RGBA bytes as ARGB pels.
pub fn rgba_to_argb(rgba: &[u8]) -> Vec<u32> {
    rgba.as_chunks::<4>().0.iter()
        .map(|p| (p[3] as u32) << 24 | (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32).collect()
}

/// A pointer's PNGs: 32 × 32 pels, and 64 × 64 for a display scale.
type Sizes = (&'static [u8], &'static [u8]);

/// The pointers' manifest: each system pointer, its files and its hot spot
/// (pels from the top-left; Breeze's `metadata.json`, as `assets/src/breeze.sh`
/// prints it).
static POINTERS: [(SystemPointer, Sizes, (i32, i32)); 9] = [
    (SystemPointer::Arrow, (asset!("pointers/arrow.png"), asset!("pointers/64/arrow.png")), (4, 4)),
    (SystemPointer::Text, (asset!("pointers/text.png"), asset!("pointers/64/text.png")), (16, 15)),
    (SystemPointer::Wait, (asset!("pointers/wait.png"), asset!("pointers/64/wait.png")), (16, 15)),
    (SystemPointer::Move, (asset!("pointers/move.png"), asset!("pointers/64/move.png")), (15, 15)),
    (SystemPointer::SizeNwse, (asset!("pointers/sizenwse.png"), asset!("pointers/64/sizenwse.png")), (16, 15)),
    (SystemPointer::SizeNesw, (asset!("pointers/sizenesw.png"), asset!("pointers/64/sizenesw.png")), (16, 15)),
    (SystemPointer::SizeWe, (asset!("pointers/sizewe.png"), asset!("pointers/64/sizewe.png")), (16, 15)),
    (SystemPointer::SizeNs, (asset!("pointers/sizens.png"), asset!("pointers/64/sizens.png")), (16, 15)),
    (SystemPointer::Illegal, (asset!("pointers/illegal.png"), asset!("pointers/64/illegal.png")), (16, 15)),
];

static DECODED_POINTERS: OnceLock<Vec<Option<Arc<PointerImage>>>> = OnceLock::new();

/// The wait pointer's later frames (Breeze's `wait-02` … `wait-23`; the
/// first is `pointers/wait.png`), shown in turn every [`WAIT_FRAME_MS`].
static WAIT_FRAMES: [Sizes; 22] = [
    (asset!("pointers/wait-02.png"), asset!("pointers/64/wait-02.png")),
    (asset!("pointers/wait-03.png"), asset!("pointers/64/wait-03.png")),
    (asset!("pointers/wait-04.png"), asset!("pointers/64/wait-04.png")),
    (asset!("pointers/wait-05.png"), asset!("pointers/64/wait-05.png")),
    (asset!("pointers/wait-06.png"), asset!("pointers/64/wait-06.png")),
    (asset!("pointers/wait-07.png"), asset!("pointers/64/wait-07.png")),
    (asset!("pointers/wait-08.png"), asset!("pointers/64/wait-08.png")),
    (asset!("pointers/wait-09.png"), asset!("pointers/64/wait-09.png")),
    (asset!("pointers/wait-10.png"), asset!("pointers/64/wait-10.png")),
    (asset!("pointers/wait-11.png"), asset!("pointers/64/wait-11.png")),
    (asset!("pointers/wait-12.png"), asset!("pointers/64/wait-12.png")),
    (asset!("pointers/wait-13.png"), asset!("pointers/64/wait-13.png")),
    (asset!("pointers/wait-14.png"), asset!("pointers/64/wait-14.png")),
    (asset!("pointers/wait-15.png"), asset!("pointers/64/wait-15.png")),
    (asset!("pointers/wait-16.png"), asset!("pointers/64/wait-16.png")),
    (asset!("pointers/wait-17.png"), asset!("pointers/64/wait-17.png")),
    (asset!("pointers/wait-18.png"), asset!("pointers/64/wait-18.png")),
    (asset!("pointers/wait-19.png"), asset!("pointers/64/wait-19.png")),
    (asset!("pointers/wait-20.png"), asset!("pointers/64/wait-20.png")),
    (asset!("pointers/wait-21.png"), asset!("pointers/64/wait-21.png")),
    (asset!("pointers/wait-22.png"), asset!("pointers/64/wait-22.png")),
    (asset!("pointers/wait-23.png"), asset!("pointers/64/wait-23.png")),
];
/// The delay between the wait pointer's frames (Breeze's metadata.json).
pub const WAIT_FRAME_MS: u64 = 30;
static DECODED_WAIT: OnceLock<Vec<Arc<PointerImage>>> = OnceLock::new();

/// Every frame of the animated wait pointer, the first one first, with its
/// hot spot; empty when a frame does not decode (the still pointer shows).
pub fn wait_frames() -> &'static [Arc<PointerImage>] {
    DECODED_WAIT.get_or_init(|| {
        let Some(first) = pointer(SystemPointer::Wait) else { return Vec::new() };
        let rest: Option<Vec<_>> = WAIT_FRAMES.iter().map(|&pngs| decode_pointer(pngs, (first.hot_x, first.hot_y))).collect();
        rest.map_or_else(Vec::new, |r| std::iter::once(first).chain(r).collect())
    })
}

/// The pack's image of system pointer `sp`, or `None` when it has none (or
/// its file did not decode): the host's own cursor shows then.
pub fn pointer(sp: SystemPointer) -> Option<Arc<PointerImage>> {
    let at = POINTERS.iter().position(|&(p, _, _)| p == sp)?;
    let all = DECODED_POINTERS.get_or_init(|| POINTERS.iter().map(|&(_, pngs, hot)| decode_pointer(pngs, hot)).collect());
    all[at].clone()
}

/// A pointer of its two PNGs, `None` when the smaller does not decode to its
/// size with the hot spot on it; without a larger picture when the other
/// does not.
fn decode_pointer((small, large): Sizes, (hot_x, hot_y): (i32, i32)) -> Option<Arc<PointerImage>> {
    let (width, height, rgba) = decode_rgba(small)?;
    let fits = width == ICON_SIZE && height == ICON_SIZE && (0..width as i32).contains(&hot_x)
               && (0..height as i32).contains(&hot_y);
    let hi = decode_rgba(large).map(|(w, h, rgba)| Arc::new(HostImage { w, h, argb: rgba_to_argb(&rgba) }));
    fits.then(|| Arc::new(PointerImage { width, height, hot_x, hot_y, rgba, hi }))
}

/// The alarms' manifest: each `WA_*` and its WAV.
static ALARMS: [(u32, &[u8]); 3] = [
    (WA_WARNING, asset!("sounds/warning.wav")),
    (WA_NOTE, asset!("sounds/note.wav")),
    (WA_ERROR, asset!("sounds/error.wav")),
];

type Sound = (PcmSpec, Vec<u8>);
static DECODED_ALARMS: OnceLock<Vec<Option<Sound>>> = OnceLock::new();

/// The PCM of `WinAlarm`'s alarm `wa` (`WA_*`), or `None` for another
/// value (or a file that did not decode).
pub fn alarm(wa: u32) -> Option<&'static Sound> {
    let at = ALARMS.iter().position(|&(w, _)| w == wa)?;
    let all = DECODED_ALARMS.get_or_init(|| ALARMS.iter()
        .map(|&(_, wav)| crate::loader::wav::parse_wav(wav).ok()).collect());
    all[at].as_ref()
}

/// A 32 × 32 RGBA PNG as icon pels: transparent below half alpha.
fn icon_from_png(png: &[u8]) -> Option<Pels> {
    let (w, h, rgba) = decode_rgba(png)?;
    if w != ICON_SIZE || h != ICON_SIZE { return None; }
    Some(rgba.as_chunks::<4>().0.iter()
        .map(|p| (p[3] >= OPAQUE_ALPHA).then(|| (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32))
        .collect())
}

/// The Warpine logo's mark (the seed, `assets/brand/`, cut by
/// `assets/src/brand.sh`; the maintainer's art, CC-BY-SA-4.0), at the sizes
/// the host is given: its windows' icon and its menu entries' icons.
pub const WARPINE_MARK_SIZES: [u32; 4] = [32, 48, 64, 128];

/// The mark at `size` (one of [`WARPINE_MARK_SIZES`]) as a PNG.
pub fn warpine_mark_png(size: u32) -> Option<&'static [u8]> {
    Some(match size {
        32 => asset!("brand/warpine-mark-32.png"),
        48 => asset!("brand/warpine-mark-48.png"),
        64 => asset!("brand/warpine-mark-64.png"),
        128 => asset!("brand/warpine-mark-128.png"),
        _ => return None,
    })
}

/// The mark at `size` as RGBA, top row first.
pub fn warpine_mark_rgba(size: u32) -> Option<Vec<u8>> {
    decode_rgba(warpine_mark_png(size)?).filter(|&(w, h, _)| w == size && h == size).map(|(_, _, rgba)| rgba)
}

/// Give a host window the mark as its icon (its title bar, the host's task
/// switcher), best effort.
pub fn set_window_icon(window: &mut sdl3::video::Window) {
    let Some(rgba) = warpine_mark_rgba(HOST_ICON_SIZE) else { return };
    let Ok(mut surface) = sdl3::surface::Surface::new(HOST_ICON_SIZE, HOST_ICON_SIZE, sdl3::pixels::PixelFormat::RGBA32) else { return };
    let pitch = surface.pitch() as usize;
    let row = HOST_ICON_SIZE as usize * 4;
    surface.with_lock_mut(|pixels| {
        for (y, src) in rgba.chunks_exact(row).enumerate() {
            if let Some(dst) = pixels.get_mut(y * pitch..y * pitch + row) { dst.copy_from_slice(src); }
        }
    });
    let _ = window.set_icon(surface);
}

/// A PNG decoded to 8-bit RGBA, top row first.
pub(super) fn decode_rgba(png: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
    // Palettes and grey become RGB(A), 16-bit samples 8-bit.
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (frame.width, frame.height);
    let data = &buf[..frame.buffer_size()];
    let rgba = match frame.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => data.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 0xFF]).collect(),
        png::ColorType::GrayscaleAlpha => data.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g, 0xFF]).collect(),
        png::ColorType::Indexed => return None,
    };
    Some((w, h, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every system icon has a 16 × 16 form that decodes, with transparent
    /// corners and soft edges, each its own.
    #[test]
    fn every_icon_has_a_mini_form() {
        for &(sptr, _) in &ICONS {
            let m = mini_icon_argb(sptr).unwrap_or_else(|| panic!("mini icon {sptr}"));
            assert_eq!(m.len(), (MINI_ICON_SIZE * MINI_ICON_SIZE) as usize);
            assert_eq!(m[0] >> 24, 0, "mini icon {sptr}: a transparent corner");
            assert!(m.iter().any(|p| (1..0xFF).contains(&(p >> 24))), "mini icon {sptr}: soft edges");
        }
        assert_eq!(mini_icon_argb(SPTR_APPICON), mini_icon_argb(SPTR_PROGRAM));
        assert_ne!(mini_icon_argb(SPTR_FILE), mini_icon_argb(SPTR_FOLDER));
    }

    /// Every system icon has a 64 × 64 render for display scales, with
    /// soft edges, whose reduction to 32 looks like the 32-pel icon.
    #[test]
    fn every_icon_has_a_render_for_display_scales() {
        for &(sptr, _) in &ICONS {
            let img = icon_host_image(sptr).unwrap_or_else(|| panic!("64-pel icon {sptr}"));
            assert_eq!((img.w, img.h, img.argb.len()), (HOST_ICON_SIZE, HOST_ICON_SIZE, 64 * 64));
            assert_eq!(img.argb[0] >> 24, 0, "icon {sptr}: a transparent corner");
            assert!(img.argb.iter().any(|p| (1..0xFF).contains(&(p >> 24))), "icon {sptr}: soft edges");
            // Reduced to 32, about as opaque as the 32-pel icon.
            let small = super::super::surface::resample_argb(&img.argb, (64, 64), (32, 32));
            let opaque = |px: &[u32]| px.iter().filter(|p| *p >> 24 >= 0x80).count() as i64;
            let want = opaque(icon_argb(sptr).expect("32-pel icon"));
            assert!((opaque(&small) - want).abs() <= want / 8 + 8, "icon {sptr}: {} vs {want}", opaque(&small));
        }
        assert!(Arc::ptr_eq(&icon_host_image(SPTR_FOLDER).unwrap(), &icon_host_image(SPTR_FOLDER).unwrap()), "decoded once");
        assert!(icon_host_image(0).is_none());
    }

    /// Every icon of the manifest decodes to 32 × 32 pels with transparent
    /// corners, and each looks different from the others.
    #[test]
    fn every_icon_decodes() {
        let n = ICON_SIZE as usize;
        let mut seen: Vec<&[Option<u32>]> = Vec::new();
        for &(sptr, _) in &ICONS {
            let pels = icon(sptr).unwrap_or_else(|| panic!("icon {sptr} decodes"));
            assert_eq!(pels.len(), n * n);
            assert_eq!(pels[0], None, "icon {sptr}: a transparent corner");
            // Breeze's outline icons (SPTR_MULTFILE's edit-copy) fill less
            // of their square than its coloured ones.
            assert!(pels.iter().filter(|p| p.is_some()).count() > n * n / 16, "icon {sptr}: drawn");
            if sptr != SPTR_APPICON {
                assert!(seen.iter().all(|s| *s != pels), "icon {sptr} is its own");
                seen.push(pels);
            }
        }
        assert_eq!(icon(SPTR_APPICON), icon(SPTR_PROGRAM), "the default application icon");
        assert_eq!(icon(0), None);
    }

    /// Every system pointer has an image in the pack, its hot spot on a
    /// drawn pel or next to one, and each looks different.
    #[test]
    fn every_pointer_decodes() {
        let all = [SystemPointer::Arrow, SystemPointer::Text, SystemPointer::Wait, SystemPointer::Move,
                   SystemPointer::SizeNwse, SystemPointer::SizeNesw, SystemPointer::SizeWe, SystemPointer::SizeNs,
                   SystemPointer::Illegal];
        let mut seen: Vec<Arc<PointerImage>> = Vec::new();
        for sp in all {
            let img = pointer(sp).unwrap_or_else(|| panic!("{sp:?} decodes"));
            assert_eq!((img.width, img.height, img.rgba.len()), (ICON_SIZE, ICON_SIZE, (ICON_SIZE * ICON_SIZE * 4) as usize));
            let alpha = |x: i32, y: i32| img.rgba[((y * ICON_SIZE as i32 + x) * 4 + 3) as usize];
            let near = (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (dx, dy)))
                .any(|(dx, dy)| alpha(img.hot_x + dx, img.hot_y + dy) > 0);
            assert!(near, "{sp:?}: the hot spot is on the drawing");
            assert_eq!(alpha(0, ICON_SIZE as i32 - 1), 0, "{sp:?}: a transparent corner");
            assert!(seen.iter().all(|s| s.rgba != img.rgba), "{sp:?} is its own");
            seen.push(img);
        }
        assert_eq!(pointer(SystemPointer::Arrow).map(|i| (i.hot_x, i.hot_y)), Some((4, 4)), "the arrow's tip (Breeze's)");
    }

    /// Each alarm is short mono PCM of its own; other values have none.
    #[test]
    fn every_alarm_decodes() {
        let mut seen: Vec<&[u8]> = Vec::new();
        for wa in [WA_WARNING, WA_NOTE, WA_ERROR] {
            let (spec, pcm) = alarm(wa).unwrap_or_else(|| panic!("alarm {wa} decodes"));
            assert_eq!((spec.freq, spec.channels), (22050, 1));
            let seconds = pcm.len() as f32 / spec.bytes_per_sec() as f32;
            assert!((0.1..=1.0).contains(&seconds), "alarm {wa}: {seconds} s");
            assert!(seen.iter().all(|s| *s != &pcm[..]), "alarm {wa} is its own");
            seen.push(pcm);
        }
        assert!(alarm(WA_ERROR + 1).is_none());
    }

    /// Only a 32 × 32 image is an icon; what does not decode gives none.
    #[test]
    fn wrong_images_are_not_icons() {
        assert_eq!(icon_from_png(b"not a png"), None);
        assert_eq!(icon_from_png(&[]), None);
    }
}
