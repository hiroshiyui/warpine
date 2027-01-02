// SPDX-License-Identifier: GPL-3.0-or-later
//! Backgrounds of the built-in controls (ADR-0208): a colour
//! (`PP_BACKGROUNDCOLOR`) and over it a wallpaper (`WRP_PP_BACKGROUNDIMAGE`,
//! Warpine's own presentation parameter, `wallpaper_codec.rs`), both
//! inherited as presentation parameters are.
//!
//! - A window that holds the wallpaper itself shows it laid out over its
//!   own rectangle; one that inherits it, over its frame's (or dialog's)
//!   whole surface, so the picture runs on behind the controls of a dialog
//!   as one picture.
//! - Fields (entry fields, list boxes, the MLE, containers' views, scroll
//!   bars' shafts) take only a wallpaper of their own, as they take only a
//!   colour of their own.
//! - The picture file is read through the drives, under the process's
//!   sandbox and its package's grants (at most [`MAX_PICTURE_FILE`]
//!   bytes); one that cannot be read leaves the colour alone.
//! - Decoded pictures and their layouts are kept in [`WallpaperCache`],
//!   bounded by entries, keyed by the file's path, size and time of its
//!   last write, so a changed file is read again.

use std::collections::VecDeque;
use std::sync::Arc;

use super::mutex_ext::MutexExt;
use super::wallpaper_codec::{decode_picture, layout, parse_value, Picture, WallpaperSpec};
use super::{Loader, Painter};
use crate::gui::surface::DrawOp;

/// Warpine's presentation parameter of a wallpaper (ADR-0208): below
/// `PP_USER` (0x8000), above every `PP_*` of the Toolkit's headers.
/// Unverified: Warpine's own number.
pub const WRP_PP_BACKGROUNDIMAGE: u32 = 0x7F00;
/// The largest picture file read.
pub const MAX_PICTURE_FILE: usize = 16 * 1024 * 1024;
/// Decoded pictures kept, and layouts kept. A layout is looked up before
/// its picture is decoded, so a window drawn again at the same size reads
/// no file: enough layouts for the Wallpaper Palette's thumbnails, the
/// desktop and a few windows at once (12 wallpapers made 4 pictures and 8
/// layouts thrash, each repaint decoding a full-size PNG again); the byte
/// bound below still caps the large ones.
const MAX_PICTURES: usize = 4;
const MAX_LAYOUTS: usize = 32;
/// The bytes of pels the cache keeps of pictures, and of layouts: older
/// ones go first, the newest stays even past it (it is being drawn), so
/// each holds at most this and one picture or layout more (Warpine's own
/// bound; a layout is a frame's size, up to `MAX_SURFACE_DIM` squared).
const MAX_PICTURE_BYTES: usize = 64 * 1024 * 1024;
const MAX_LAYOUT_BYTES: usize = 64 * 1024 * 1024;

/// The bytes of `pels` 32-bit pels.
fn pel_bytes(pels: usize) -> usize {
    pels.saturating_mul(std::mem::size_of::<u32>())
}

/// A file's identity for the cache: its path, size and last write.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Stamp {
    path: String,
    size: u64,
    written: (u16, u16),
}

/// A layout's key: the picture, then its mode, scale and the surface's size.
type LayoutKey = (Stamp, u32, u32, u32, u32);

/// The process's decoded pictures and their layouts.
#[derive(Default)]
pub struct WallpaperCache {
    pictures: VecDeque<(Stamp, Option<Arc<Picture>>)>,
    layouts: VecDeque<(LayoutKey, Arc<Vec<u32>>)>,
}

impl WallpaperCache {
    fn picture(&self, stamp: &Stamp) -> Option<Option<Arc<Picture>>> {
        self.pictures.iter().find(|(s, _)| s == stamp).map(|(_, p)| p.clone())
    }

    fn keep_picture(&mut self, stamp: Stamp, pic: Option<Arc<Picture>>) {
        self.pictures.retain(|(s, _)| s.path != stamp.path);
        if self.pictures.len() >= MAX_PICTURES { self.pictures.pop_front(); }
        self.pictures.push_back((stamp, pic));
        let bytes = |q: &VecDeque<(Stamp, Option<Arc<Picture>>)>|
            q.iter().map(|(_, p)| p.as_ref().map_or(0, |p| pel_bytes(p.argb.len()))).sum::<usize>();
        while self.pictures.len() > 1 && bytes(&self.pictures) > MAX_PICTURE_BYTES { self.pictures.pop_front(); }
    }

    fn layout(&self, key: &LayoutKey) -> Option<Arc<Vec<u32>>> {
        self.layouts.iter().find(|(k, _)| k == key).map(|(_, l)| l.clone())
    }

    fn keep_layout(&mut self, key: LayoutKey, l: Arc<Vec<u32>>) {
        if self.layouts.len() >= MAX_LAYOUTS { self.layouts.pop_front(); }
        self.layouts.push_back((key, l));
        let bytes = |q: &VecDeque<(LayoutKey, Arc<Vec<u32>>)>| q.iter().map(|(_, l)| pel_bytes(l.len())).sum::<usize>();
        while self.layouts.len() > 1 && bytes(&self.layouts) > MAX_LAYOUT_BYTES { self.layouts.pop_front(); }
    }
}

/// The most pels [`Loader::pels_behind`] reads for one judgement, and the
/// longest side of the rectangle it looks at (ADR-0208).
const MAX_SAMPLED_PELS: usize = 4096;
const MAX_SAMPLED_SIDE: i32 = 4096;

impl Loader {
    /// The luminance range of the pels of `frame`'s surface in the
    /// rectangle `(x, y, cx, cy)` (inside `clip` when given; ADR-0208);
    /// `None` when none of them is on the surface. At most
    /// [`MAX_SAMPLED_PELS`] are read, spread over the rectangle.
    pub(crate) fn pels_behind(&self, frame: u32, (x, y, cx, cy): (i32, i32, i32, i32),
                              clip: Option<&crate::gui::region::Region>) -> Option<crate::gui::contrast::Range> {
        let surface = self.shared.window_mgr.lock_or_recover().frame_surface(frame)?;
        let s = surface.lock_or_recover();
        let (cx, cy) = (cx.clamp(1, MAX_SAMPLED_SIDE), cy.clamp(1, MAX_SAMPLED_SIDE));
        let step = (((cx as i64 * cy as i64) / MAX_SAMPLED_PELS as i64) as f64).sqrt().max(1.0) as i32;
        let pels = (0..cy).step_by(step as usize).flat_map(|dy| (0..cx).step_by(step as usize).map(move |dx| (dx, dy)))
            .map(|(dx, dy)| (x.saturating_add(dx), y.saturating_add(dy)))
            .filter(|&(px, py)| clip.is_none_or(|c| c.contains(px, py)))
            .filter_map(|(px, py)| s.pel(px, py));
        crate::gui::contrast::Range::of_pels(pels)
    }

    /// A field's sunken box `(x, y, cx, cy)` filled with `fill`, and its
    /// own wallpaper inside the border (ADR-0208).
    pub(crate) fn sunken_field(&self, p: &Painter, hwnd: u32, (x, y, cx, cy): (i32, i32, i32, i32), fill: u32) {
        // (An entry field may have none: `pm_fieldtext.rs`.)
        if !self.shared.window_mgr.lock_or_recover().has_field_border(hwnd) {
            self.fill_background(p, hwnd, (x, y, x + cx - 1, y + cy - 1), fill, true);
            return;
        }
        super::sunken_box(p, (x, y, cx, cy), fill);
        if cx > 4 && cy > 4 && self.wallpaper_of(hwnd, true).is_some() {
            self.fill_background(p, hwnd, (x + 2, y + 2, x + cx - 2, y + cy - 2), fill, true);
        }
    }

    /// The wallpaper `hwnd` shows and whether it holds it itself;
    /// `own_only`: only its own (a field's).
    pub(crate) fn wallpaper_of(&self, hwnd: u32, own_only: bool) -> Option<(WallpaperSpec, bool)> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let own = wm.get_window(hwnd)?.pres_params.get(WRP_PP_BACKGROUNDIMAGE).and_then(parse_value);
        if let Some(own) = own { return Some((own, true)); }
        if own_only { return None; }
        let (_, v) = wm.query_pres_param(hwnd, WRP_PP_BACKGROUNDIMAGE, 0, 0)?;
        parse_value(&v).map(|s| (s, false))
    }

    /// The cache's identity of the file at `path`: its size and last
    /// write; `None` when there is no such file.
    fn wallpaper_stamp(&self, path: &str) -> Option<Stamp> {
        let st = self.shared.drive_mgr.lock_or_recover().query_path_info(path, 1).ok()?;
        Some(Stamp { path: path.to_ascii_uppercase(), size: st.file_size, written: (st.last_write_date, st.last_write_time) })
    }

    /// The decoded picture at `path` (read through the drives), as `stamp`
    /// names it; `None` when it cannot be read or decoded.
    fn wallpaper_picture(&self, path: &str, stamp: &Stamp) -> Option<Arc<Picture>> {
        if let Some(p) = self.shared.wallpapers.lock_or_recover().picture(stamp) {
            return p;
        }
        let pic = (stamp.size <= MAX_PICTURE_FILE as u64)
            .then(|| super::vfs::read_whole_file_unlocked(&self.shared.drive_mgr, path, MAX_PICTURE_FILE).ok())
            .flatten()
            .and_then(|bytes| decode_picture(&bytes))
            .map(Arc::new);
        self.shared.wallpapers.lock_or_recover().keep_picture(stamp.clone(), pic.clone());
        pic
    }

    /// Fill `rect` (`(x1, y1, x2, y2)`, inclusive, in `p`'s surface) of
    /// window `hwnd` with `color`, and draw over it the wallpaper the
    /// window shows (its own only when `own_only`).
    pub(crate) fn fill_background(&self, p: &Painter, hwnd: u32, rect: (i32, i32, i32, i32), color: u32, own_only: bool) {
        p.fill(rect, color);
        let Some((spec, own)) = self.wallpaper_of(hwnd, own_only) else { return };
        let path = super::codepage::cp_decode(&spec.path, self.window_codepage(hwnd));
        let Some(stamp) = self.wallpaper_stamp(&path) else { return };
        // The area the picture is laid out over, in the surface.
        let area = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let whole = wm.frame_surface(p.frame).map(|s| {
                let s = s.lock_or_recover();
                (0, 0, s.width as i32, s.height as i32)
            });
            let top = hwnd == p.frame || wm.is_top_dialog(hwnd);
            if own && !top { Some(wm.get_abs_rect_in_frame(hwnd)) } else { whole }
        };
        let Some((ax, ay, aw, ah)) = area else { return };
        if aw <= 0 || ah <= 0 { return; }
        let key = (stamp, spec.mode, spec.scale, aw as u32, ah as u32);
        let cached = self.shared.wallpapers.lock_or_recover().layout(&key);
        let laid = match cached {
            Some(l) => l,
            None => {
                let Some(pic) = self.wallpaper_picture(&path, &key.0) else { return };
                let Some(l) = layout(&pic, spec.mode, spec.scale, aw as u32, ah as u32) else { return };
                let l = Arc::new(l);
                self.shared.wallpapers.lock_or_recover().keep_layout(key, l.clone());
                l
            }
        };
        // Only the part inside `rect`.
        let (x1, y1, x2, y2) = (rect.0.min(rect.2), rect.1.min(rect.3), rect.0.max(rect.2), rect.1.max(rect.3));
        let (bx0, by0) = (x1.max(ax), y1.max(ay));
        let (bx1, by1) = (x2.min(ax + aw - 1), y2.min(ay + ah - 1));
        if bx0 > bx1 || by0 > by1 { return; }
        let (w, h) = ((bx1 - bx0 + 1) as usize, (by1 - by0 + 1) as usize);
        let mut argb = Vec::with_capacity(w * h);
        for y in by0..=by1 {
            let row = (y - ay) as usize * aw as usize;
            let from = row + (bx0 - ax) as usize;
            argb.extend_from_slice(&laid[from..from + w]);
        }
        p.op(DrawOp::BlitAlpha { x: bx0, y: by0, w: w as u32, h: h as u32, argb, hi: None });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::wallpaper_codec::{encode_value, WRP_BG_TILED};

    #[test]
    fn the_cache_keeps_a_bounded_number_and_replaces_a_changed_file() {
        let mut c = WallpaperCache::default();
        let stamp = |p: &str, size| Stamp { path: p.to_string(), size, written: (0, 0) };
        for i in 0..MAX_PICTURES + 2 {
            c.keep_picture(stamp(&format!("P{i}"), 1), None);
        }
        assert_eq!(c.pictures.len(), MAX_PICTURES);
        c.keep_picture(stamp("P5", 2), None);
        assert_eq!(c.pictures.iter().filter(|(s, _)| s.path == "P5").count(), 1, "a changed file replaces its entry");
        assert_eq!(c.picture(&stamp("P5", 1)), None, "the old stamp is gone");
    }

    /// Past the byte budget the oldest go, the newest stays even alone
    /// past it (it is being drawn).
    #[test]
    fn the_cache_keeps_a_bounded_number_of_bytes() {
        let mut c = WallpaperCache::default();
        let stamp = |p: &str| Stamp { path: p.to_string(), size: 1, written: (0, 0) };
        let quarter = MAX_LAYOUT_BYTES / 4 / std::mem::size_of::<u32>();
        for i in 0..6u32 {
            c.keep_layout((stamp("P"), 0, 1, i, 1), Arc::new(vec![0; quarter]));
        }
        assert_eq!(c.layouts.len(), 4, "four quarters of the budget");
        assert_eq!(c.layouts.back().map(|(k, _)| k.3), Some(5), "the newest kept");
        c.keep_layout((stamp("P"), 0, 1, 9, 1), Arc::new(vec![0; quarter * 5]));
        assert_eq!(c.layouts.len(), 1, "a layout past the budget alone");
        let big = |i| Some(Arc::new(Picture { w: 1, h: 1, argb: vec![0; MAX_PICTURE_BYTES / 2 / std::mem::size_of::<u32>() + i] }));
        for i in 0..3 { c.keep_picture(stamp(&format!("Q{i}")), big(i)); }
        assert_eq!(c.pictures.len(), 1, "each over half the budget: the newest alone");
    }

    /// Enough layouts for the Wallpaper Palette's thumbnails (12
    /// wallpapers and its Default), the desktop and a few windows, each
    /// found again without its picture.
    #[test]
    fn the_cache_keeps_a_palettes_layouts() {
        let mut c = WallpaperCache::default();
        let stamp = |p: &str| Stamp { path: p.to_string(), size: 1, written: (0, 0) };
        for i in 0..20u32 {
            c.keep_layout((stamp(&format!("W{i}")), 0, 1, 80, 45), Arc::new(vec![0; 80 * 45]));
        }
        assert!((0..20u32).all(|i| c.layout(&(stamp(&format!("W{i}")), 0, 1, 80, 45)).is_some()));
        assert!(c.pictures.is_empty(), "no picture needed for a layout");
    }

    #[test]
    fn a_window_shows_its_own_wallpaper_or_its_owners() {
        let loader = Loader::new_mock();
        let (frame, child) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let frame = wm.create_window("App".into(), 0, 0);
            let child = wm.create_window("WC_STATIC".into(), frame, 0);
            wm.get_window_mut(child).unwrap().owner = frame;
            let v = encode_value(&WallpaperSpec { mode: WRP_BG_TILED, scale: 1, path: b"C:\\P.PNG".to_vec() });
            wm.get_window_mut(frame).unwrap().pres_params.set(WRP_PP_BACKGROUNDIMAGE, &v);
            (frame, child)
        };
        assert_eq!(loader.wallpaper_of(frame, true).map(|(s, own)| (s.mode, own)), Some((WRP_BG_TILED, true)));
        assert_eq!(loader.wallpaper_of(child, false).map(|(_, own)| own), Some(false), "inherited");
        assert_eq!(loader.wallpaper_of(child, true), None, "a field takes only its own");
    }

    /// A static control in a dialog that holds a 2 × 2 PNG wallpaper,
    /// tiled: the picture's pels are drawn behind it over the colour, and a
    /// file that cannot be read leaves the colour alone.
    #[test]
    fn a_dialogs_wallpaper_is_drawn_behind_its_controls() {
        use super::super::pm_presparam::PP_BACKGROUNDCOLOR;
        use super::super::wallpaper_codec::WRP_BG_TILED;
        let loader = Loader::new_mock();
        let dir = tempfile::tempdir().expect("tempdir");
        loader.shared.drive_mgr.lock_or_recover().mount(2,
            Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).expect("backend")));
        let mut png = Vec::new();
        {
            let mut e = png::Encoder::new(&mut png, 2, 2);
            e.set_color(png::ColorType::Rgb);
            e.set_depth(png::BitDepth::Eight);
            let mut w = e.write_header().unwrap();
            w.write_image_data(&[255, 0, 0, 255, 0, 0, 255, 0, 0, 255, 0, 0]).unwrap();
        }
        std::fs::write(dir.path().join("RED.PNG"), &png).unwrap();
        let paint_as = |path: &str, style: u32, cy: i32, text: &str, (px, py): (i32, i32)| {
            let (frame, ctl) = {
                let mut wm = loader.shared.window_mgr.lock_or_recover();
                let frame = wm.create_window(super::super::pm_types::WindowManager::DIALOG_CLASS.into(), 0, 0);
                let w = wm.get_window_mut(frame).unwrap();
                (w.cx, w.cy, w.visible) = (100, 60, true);
                let v = encode_value(&WallpaperSpec { mode: WRP_BG_TILED, scale: 1, path: path.as_bytes().to_vec() });
                w.pres_params.set(WRP_PP_BACKGROUNDIMAGE, &v);
                w.pres_params.set(PP_BACKGROUNDCOLOR, &0x0000_FF00u32.to_le_bytes());
                let ctl = wm.create_window("WC_STATIC".into(), frame, 0);
                let w = wm.get_window_mut(ctl).unwrap();
                (w.x, w.y, w.cx, w.cy, w.style, w.owner, w.visible) = (10, 10, 40, cy, style, frame, true);
                w.text = text.into();
                (frame, ctl)
            };
            loader.dispatch_builtin_control(ctl, super::super::constants::WM_PAINT, 0, 0);
            let s = loader.shared.window_mgr.lock_or_recover().frame_surface(frame).unwrap();
            s.lock_or_recover().pel(px, py)
        };
        let paint = |path: &str| paint_as(path, super::super::constants::SS_TEXT, 20, "", (15, 25));
        assert_eq!(paint("C:\\RED.PNG"), Some(0x00FF_0000), "the picture");
        assert_eq!(paint("C:\\MISSING.PNG"), Some(0x0000_FF00), "the colour alone");
        // A group box's title: the gap it makes in the frame's top edge
        // shows the picture, as the band around it does (the pel left of
        // the text, above the edge's line).
        let gap = (10 + super::super::CONTROL_TEXT_INSET - 1, 47);
        assert_eq!(paint_as("C:\\RED.PNG", super::super::constants::SS_GROUPBOX, 40, "Group", gap), Some(0x00FF_0000),
                   "the picture behind a group box's title");
    }

    /// Round nine P6: a spin button in a dialog holding a picture shows it
    /// under its arrows' faces, edged as before; without one, the faces.
    #[test]
    fn a_spin_buttons_arrows_show_the_picture() {
        use super::super::constants::{SPBS_MASTER, WM_PAINT};
        use super::super::wallpaper_codec::WRP_BG_TILED;
        let loader = Loader::new_mock();
        let dir = tempfile::tempdir().expect("tempdir");
        loader.shared.drive_mgr.lock_or_recover().mount(2,
            Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).expect("backend")));
        let mut png = Vec::new();
        {
            let mut e = png::Encoder::new(&mut png, 1, 1);
            e.set_color(png::ColorType::Rgb);
            e.set_depth(png::BitDepth::Eight);
            e.write_header().unwrap().write_image_data(&[255, 0, 0]).unwrap();
        }
        std::fs::write(dir.path().join("RED.PNG"), &png).unwrap();
        let paint = |picture: bool| {
            let (frame, spin) = {
                let mut wm = loader.shared.window_mgr.lock_or_recover();
                let frame = wm.create_window(super::super::pm_types::WindowManager::DIALOG_CLASS.into(), 0, 0);
                let w = wm.get_window_mut(frame).unwrap();
                (w.cx, w.cy, w.visible) = (200, 60, true);
                if picture {
                    let v = encode_value(&WallpaperSpec { mode: WRP_BG_TILED, scale: 1, path: b"C:\\RED.PNG".to_vec() });
                    w.pres_params.set(WRP_PP_BACKGROUNDIMAGE, &v);
                }
                let spin = wm.create_window(super::super::pm_spin::CLASS_SPINBUTTON.into(), frame, 0);
                let w = wm.get_window_mut(spin).unwrap();
                (w.x, w.y, w.cx, w.cy, w.style, w.owner, w.visible) = (10, 10, 100, 24, SPBS_MASTER, frame, true);
                wm.build_spin(spin);
                (frame, spin)
            };
            loader.dispatch_builtin_control(spin, WM_PAINT, 0, 0);
            let [_, (ax, ay, aw, ah), _] = super::super::pm_spin::spin_layout(SPBS_MASTER, 100, 24);
            let s = loader.shared.window_mgr.lock_or_recover().frame_surface(frame).unwrap();
            // Inside the up arrow's edges, beside its glyph.
            let pel = s.lock_or_recover().pel(10 + ax + 3, 10 + ay + ah - 4);
            (pel, aw)
        };
        let (plain, aw) = paint(false);
        assert!(aw > 0);
        assert_ne!(plain, Some(0x00FF_0000), "the face without a picture");
        assert_eq!(paint(true).0, Some(0x00FF_0000), "the picture under the face");
    }
}
