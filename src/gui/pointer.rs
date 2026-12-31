// SPDX-License-Identifier: GPL-3.0-or-later
//
// The host mouse cursor that shows the PM pointer.
//
// API threads decide which pointer PM shows (`loader::pm_pointer`) and send
// its shape with `GUIMessage::SetPointer`; SDL cursors are not `Send`, so
// they are created and kept here, on the GUI thread. A system pointer
// (`SPTR_*`) becomes an SDL colour cursor of its image in the assets pack
// (ADR-0141), the same on every host; the nearest SDL system cursor only
// when that cannot be made. A pointer loaded from a resource becomes an SDL
// colour cursor built from its RGBA image. At a display scale the cursors
// are as large as the pels beside them, and as sharp as their pictures are
// (`cursor_pictures`, ADR-0159 addendum).

use std::collections::HashMap;
use std::time::{Duration, Instant};
use std::sync::Arc;

use log::debug;
use sdl3::mouse::{Cursor, MouseUtil, SystemCursor};
use sdl3::pixels::PixelFormat;

/// The PM system pointers: each has an image in the assets pack and an SDL
/// system cursor of the same kind (the fallback).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SystemPointer {
    Arrow,
    /// The I-beam (`SPTR_TEXT`).
    Text,
    Wait,
    /// `SPTR_SIZE` and `SPTR_MOVE` (four-headed arrows).
    Move,
    SizeNwse,
    SizeNesw,
    SizeWe,
    SizeNs,
    Illegal,
}

impl SystemPointer {
    /// The SDL system cursor shown for it when the pack's image cannot be.
    pub fn sdl_cursor(self) -> SystemCursor {
        match self {
            SystemPointer::Arrow => SystemCursor::Arrow,
            SystemPointer::Text => SystemCursor::IBeam,
            SystemPointer::Wait => SystemCursor::Wait,
            SystemPointer::Move => SystemCursor::SizeAll,
            SystemPointer::SizeNwse => SystemCursor::SizeNWSE,
            SystemPointer::SizeNesw => SystemCursor::SizeNESW,
            SystemPointer::SizeWe => SystemCursor::SizeWE,
            SystemPointer::SizeNs => SystemCursor::SizeNS,
            SystemPointer::Illegal => SystemCursor::No,
        }
    }
}

/// A pointer image: `width` × `height` RGBA pels (red, green, blue, alpha
/// bytes), top row first; the hot spot counts from the top-left pel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PointerImage {
    pub width: u32,
    pub height: u32,
    pub hot_x: i32,
    pub hot_y: i32,
    pub rgba: Vec<u8>,
    /// The same picture larger (a system icon's or pointer's 64-pel
    /// render), drawn or shown in its place at a display scale (HiDPI step
    /// 5); never sent to the desktop server.
    pub hi: Option<Arc<super::surface::HostImage>>,
}

/// What the host cursor shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointerShape {
    System(SystemPointer),
    Image(Arc<PointerImage>),
}

/// The protocol form of PM pointer `shape` for the desktop server. An image
/// larger than the socket takes (`MAX_POINTER_SIDE`) is scaled down to fit,
/// its proportions and hot spot kept (round eight P11; it showed as the
/// arrow before); a malformed one shows as the arrow.
pub fn to_protocol(shape: Option<PointerShape>) -> crate::desktop::proto::Pointer {
    use crate::desktop::proto::{Pointer, MAX_POINTER_SIDE};
    match shape {
        None => Pointer::Hidden,
        Some(PointerShape::System(p)) => Pointer::System(super::desktop_events::pointer_index(p)),
        Some(PointerShape::Image(img)) if img.width > 0 && img.height > 0
            && img.rgba.len() as u64 == u64::from(img.width) * u64::from(img.height) * 4 => {
            let (width, height, hot_x, hot_y, rgba) = fit_pointer(img.width, img.height, img.hot_x, img.hot_y, &img.rgba, MAX_POINTER_SIDE);
            // The server takes only a hot spot inside the image.
            Pointer::Image { width, height, hot_x: hot_x.clamp(0, width as i32 - 1), hot_y: hot_y.clamp(0, height as i32 - 1), rgba }
        }
        Some(PointerShape::Image(_)) => Pointer::System(0),
    }
}

/// An RGBA pointer image of `w` × `h` (rows top first) within `side` × `side`:
/// itself when it fits, else scaled down by the nearest pel, both sides by
/// the same factor, with its hot spot.
fn fit_pointer(w: u32, h: u32, hot_x: i32, hot_y: i32, rgba: &[u8], side: u32) -> (u32, u32, i32, i32, Vec<u8>) {
    if w <= side && h <= side { return (w, h, hot_x, hot_y, rgba.to_vec()); }
    let big = w.max(h);
    let shrink = |v: u32| u32::try_from(u64::from(v) * u64::from(side) / u64::from(big)).unwrap_or(side).max(1);
    let (nw, nh) = (shrink(w), shrink(h));
    let mut out = Vec::with_capacity(nw as usize * nh as usize * 4);
    for y in 0..nh {
        let sy = (u64::from(y) * u64::from(h) / u64::from(nh)) as usize;
        for x in 0..nw {
            let sx = (u64::from(x) * u64::from(w) / u64::from(nw)) as usize;
            let i = (sy * w as usize + sx) * 4;
            out.extend_from_slice(&rgba[i..i + 4]);
        }
    }
    let scale = |v: i32, from: u32, to: u32| (i64::from(v) * i64::from(to) / i64::from(from)) as i32;
    (nw, nh, scale(hot_x, w, nw), scale(hot_y, h, nh), out)
}

/// The shape a program's protocol message names: `Some(None)` hides the
/// pointer, `None` is no system pointer.
pub fn from_protocol(p: crate::desktop::proto::Pointer) -> Option<Option<PointerShape>> {
    use crate::desktop::proto::Pointer;
    Some(match p {
        Pointer::Hidden => None,
        Pointer::System(i) => Some(PointerShape::System(*super::desktop_events::SYSTEM_POINTERS.get(i as usize)?)),
        Pointer::Image { width, height, hot_x, hot_y, rgba } =>
            Some(PointerShape::Image(Arc::new(PointerImage { width, height, hot_x, hot_y, rgba, hi: None }))),
    })
}

/// The host cursor, owned by the GUI thread.
pub struct HostPointer {
    mouse: MouseUtil,
    /// The system pointers' cursors created so far, the pack's images or
    /// SDL's own (SDL keeps showing a cursor only while it exists).
    system: HashMap<SystemPointer, Cursor>,
    /// The colour cursor of the image shown now.
    image: Option<Cursor>,
    /// The shape last applied; `None` = hidden.
    shown: Option<PointerShape>,
    /// The animated wait pointer's cursors (ADR-0147 addendum), made at
    /// its first use, the frame shown and when the next one is due.
    wait: Vec<Cursor>,
    frame: usize,
    next_frame: Option<Instant>,
    /// Fingers moved it last.
    touched: bool,
    scale: CursorScale,
    /// The shape a program asked for since the last [`Self::settle`].
    asked: Option<Option<PointerShape>>,
}

/// How large a pel is on the display: `points` in the window's points,
/// which SDL takes a cursor's size in, and `pixels` in the display's.
/// They differ where the system enlarges windows itself (Wayland).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CursorScale {
    pub points: f32,
    pub pixels: f32,
}

impl CursorScale {
    /// Of a window whose points are `density` pixels each, at the session's
    /// scale `dp`.
    pub fn of(dp: f32, density: f32) -> CursorScale {
        CursorScale { points: super::scale::points_per_pel(dp, density), pixels: dp }
    }
}

impl HostPointer {
    pub fn new(mouse: MouseUtil) -> Self {
        HostPointer { mouse, system: HashMap::new(), image: None,
                      shown: Some(PointerShape::System(SystemPointer::Arrow)),
                      wait: Vec::new(), frame: 0, next_frame: None, touched: false,
                      scale: CursorScale { points: 1.0, pixels: 1.0 }, asked: None }
    }

    /// Show `shape`, or hide the cursor for `None`. A cursor SDL cannot
    /// create (the `dummy` video driver has none) leaves the old one: the
    /// program does not notice.
    pub fn apply(&mut self, shape: Option<PointerShape>) {
        self.asked = None;
        self.show(shape);
        if self.touched { self.mouse.show_cursor(false); }
    }

    /// Show `shape` at the next [`Self::settle`]: a cursor is made once a
    /// round of the GUI loop, however many a program asks for in it.
    pub fn ask(&mut self, shape: Option<PointerShape>) { self.asked = Some(shape); }

    /// Before the GUI loop waits: the display's scale, and the last shape
    /// asked for.
    pub fn settle(&mut self, scale: CursorScale) {
        let asked = self.asked.take();
        self.set_scale(scale);
        if let Some(shape) = asked { self.apply(shape); }
    }

    /// The display's scale is `scale` (looked at in every round of the GUI
    /// loop: a window may come to another display): when it changed, the
    /// cursors are made again and the one shown is shown at it.
    pub fn set_scale(&mut self, scale: CursorScale) {
        if scale == self.scale { return; }
        self.scale = scale;
        // SDL shows a cursor only while it exists: the old ones go last.
        let _old = (std::mem::take(&mut self.system), std::mem::take(&mut self.wait), self.image.take());
        let shown = self.shown.take();
        self.apply(shown);
    }

    pub fn is_touched(&self) -> bool { self.touched }

    /// Whether fingers move the pointer now: it is hidden then, whatever
    /// programs ask for.
    pub fn moved_by_touch(&mut self, touched: bool) {
        if touched == self.touched { return; }
        self.touched = touched;
        self.mouse.show_cursor(!touched && self.shown.is_some());
    }

    fn show(&mut self, shape: Option<PointerShape>) {
        if shape == self.shown { return; }
        self.next_frame = None;
        if shape == Some(PointerShape::System(SystemPointer::Wait)) && self.start_wait() {
            self.image = None;
            self.mouse.show_cursor(true);
            self.shown = shape;
            return;
        }
        match &shape {
            None => self.mouse.show_cursor(false),
            Some(PointerShape::System(sp)) => {
                if !self.system.contains_key(sp) {
                    let pack = super::assets::pointer(*sp).and_then(|img| color_cursor(&img, self.scale)
                        .inspect_err(|e| debug!("no colour cursor for {sp:?}: {e}")).ok());
                    match pack.map_or_else(|| Cursor::from_system(sp.sdl_cursor()), Ok) {
                        Ok(c) => { self.system.insert(*sp, c); }
                        Err(e) => debug!("no SDL cursor for {sp:?}: {e}"),
                    }
                }
                if let Some(c) = self.system.get(sp) { c.set(); }
                self.image = None;
                self.mouse.show_cursor(true);
            }
            Some(PointerShape::Image(img)) => {
                match color_cursor(img, self.scale) {
                    Ok(c) => { c.set(); self.image = Some(c); }
                    Err(e) => debug!("no SDL colour cursor: {e}"),
                }
                self.mouse.show_cursor(true);
            }
        }
        self.shown = shape;
    }
}

impl HostPointer {
    /// The image of the pointer shown now (a system pointer's from the
    /// assets pack, the wait pointer's current frame), for a `pdump`;
    /// `None` when hidden or without an image.
    pub fn current_image(&self) -> Option<Arc<PointerImage>> {
        if self.touched { return None; }
        match self.asked.as_ref().unwrap_or(&self.shown).as_ref()? {
            PointerShape::Image(img) => Some(img.clone()),
            PointerShape::System(SystemPointer::Wait) if self.next_frame.is_some() && self.asked.is_none() =>
                super::assets::wait_frames().get(self.frame).cloned(),
            PointerShape::System(sp) => super::assets::pointer(*sp),
        }
    }

    /// Show the animated wait pointer's first frame; false when its frames
    /// cannot be made (the still pointer shows then).
    fn start_wait(&mut self) -> bool {
        if self.wait.is_empty() {
            let made: Result<Vec<_>, _> = super::assets::wait_frames().iter().map(|f| color_cursor(f, self.scale)).collect();
            match made {
                Ok(c) if !c.is_empty() => self.wait = c,
                Ok(_) => return false,
                Err(e) => { debug!("no animated wait cursor: {e}"); return false; }
            }
        }
        self.frame = 0;
        self.wait[0].set();
        self.next_frame = Some(Instant::now() + Duration::from_millis(super::assets::WAIT_FRAME_MS));
        true
    }

    /// Advance the animated wait pointer when its next frame is due at
    /// `now`. Returns when the next frame is due (`None`: not animating),
    /// for the GUI loop's wait.
    pub fn tick(&mut self, now: Instant) -> Option<Instant> {
        let due = self.next_frame?;
        if now >= due && !self.wait.is_empty() {
            self.frame = next_wait_frame(self.frame, self.wait.len());
            self.wait[self.frame].set();
            self.next_frame = Some(due.max(now - Duration::from_millis(super::assets::WAIT_FRAME_MS))
                + Duration::from_millis(super::assets::WAIT_FRAME_MS));
        }
        self.next_frame
    }
}

/// The frame after `frame` of `n`, round again.
fn next_wait_frame(frame: usize, n: usize) -> usize {
    (frame + 1) % n.max(1)
}

/// Draw pointer image `img` into `pixels` (`width` × `height`, 0x00RRGGBB,
/// top row first) with its hot spot at `(x, y)`, blended by its alpha.
pub fn draw_pointer_into(pixels: &mut [u32], width: u32, height: u32, img: &PointerImage, (x, y): (i32, i32)) {
    let (ox, oy) = (x.saturating_sub(img.hot_x), y.saturating_sub(img.hot_y));
    for row in 0..img.height as i32 {
        for col in 0..img.width as i32 {
            let (px, py) = (ox + col, oy + row);
            if px < 0 || py < 0 || px >= width as i32 || py >= height as i32 { continue; }
            let i = ((row as u32 * img.width + col as u32) * 4) as usize;
            let Some(c) = img.rgba.get(i..i + 4) else { continue };
            let argb = (c[3] as u32) << 24 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32;
            let at = py as usize * width as usize + px as usize;
            if let Some(d) = pixels.get_mut(at) { *d = super::surface::blend_over(argb, *d); }
        }
    }
}

/// A picture of a cursor: RGBA bytes, top row first.
#[derive(Debug, PartialEq, Eq)]
struct Picture { width: u32, height: u32, rgba: Vec<u8> }

/// A cursor's pictures at `scale`, with the hot spot in the first: that in
/// the window's points, as large as SDL shows the cursor; and where the
/// display has more pixels than the window points, that in its pixels.
fn cursor_pictures(img: &PointerImage, scale: CursorScale) -> (Picture, (i32, i32), Option<Picture>) {
    let at = |k: f32| {
        let size = |pels: u32| ((pels as f32 * k).round() as u32).max(1);
        picture_at(img, size(img.width), size(img.height))
    };
    let first = at(scale.points);
    let hot = |pel: i32, size: u32| ((pel as f32 * scale.points).round() as i32).clamp(0, size as i32 - 1);
    let hot = (hot(img.hot_x, first.width), hot(img.hot_y, first.height));
    let sharp = Some(at(scale.pixels)).filter(|p| (p.width, p.height) != (first.width, first.height));
    (first, hot, sharp)
}

/// `img` as `width` × `height` pixels, from its larger picture where that
/// has more to show: each pixel is the mean of what it covers, so a whole
/// scale of the pels keeps them sharp.
fn picture_at(img: &PointerImage, width: u32, height: u32) -> Picture {
    let hi = img.hi.as_ref().filter(|_| width > img.width || height > img.height)
        .map(|hi| (hi.w, hi.h, hi.argb.iter().flat_map(|p| { let [a, r, g, b] = p.to_be_bytes(); [r, g, b, a] }).collect::<Vec<u8>>()));
    let (sw, sh, src) = match &hi {
        Some((w, h, rgba)) => (*w, *h, rgba),
        None => (img.width, img.height, &img.rgba),
    };
    if (sw, sh) == (width, height) { return Picture { width, height, rgba: src.clone() }; }
    let (columns, rows) = (covered(sw, width), covered(sh, height));
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for row in &rows {
        for column in &columns {
            // Colours weigh by their alpha: a clear pixel has none.
            let mut sum = [0.0f32; 4];
            for &(y, wy) in row {
                for &(x, wx) in column {
                    let Some(&[r, g, b, a]) = src.as_chunks::<4>().0.get(y * sw as usize + x) else { continue };
                    let weight = wx * wy * f32::from(a);
                    for (s, c) in sum.iter_mut().zip([r, g, b]) { *s += weight * f32::from(c); }
                    sum[3] += weight;
                }
            }
            let alpha = sum[3];
            let colour = |c: f32| if alpha > 0.0 { (c / alpha).round() as u8 } else { 0 };
            rgba.extend([colour(sum[0]), colour(sum[1]), colour(sum[2]), alpha.round() as u8]);
        }
    }
    Picture { width, height, rgba }
}

/// For each of `to` places over `from`: those of `from` it covers, with
/// the share of it each has.
fn covered(from: u32, to: u32) -> Vec<Vec<(usize, f32)>> {
    let step = from as f32 / to as f32;
    (0..to).map(|i| {
        let (start, end) = (i as f32 * step, (i + 1) as f32 * step);
        (start as u32..(end.ceil() as u32).min(from)).filter_map(|p| {
            let share = (end.min((p + 1) as f32) - start.max(p as f32)) / step;
            (share > 0.0).then_some((p as usize, share))
        }).collect()
    }).collect()
}

/// An SDL colour cursor of `img` at `scale`.
fn color_cursor(img: &PointerImage, scale: CursorScale) -> Result<Cursor, sdl3::Error> {
    let (first, (hot_x, hot_y), sharp) = cursor_pictures(img, scale);
    let mut surface = sdl_surface(&first)?;
    if let Some(sharp) = sharp
        && let Err(e) = sdl_surface(&sharp).and_then(|s| crate::sdl_images::add_alternate(&mut surface, &s)) {
        debug!("the cursor stays enlarged: {e}");
    }
    Cursor::from_surface(surface, hot_x, hot_y)
}

/// A surface of `picture`.
fn sdl_surface(picture: &Picture) -> Result<sdl3::surface::Surface<'static>, sdl3::Error> {
    let mut surface = sdl3::surface::Surface::new(picture.width, picture.height, PixelFormat::RGBA32)?;
    let pitch = surface.pitch() as usize;
    let row = picture.width as usize * 4;
    surface.with_lock_mut(|pixels| {
        for (y, src) in picture.rgba.chunks_exact(row).take(picture.height as usize).enumerate() {
            if let Some(dst) = pixels.get_mut(y * pitch..y * pitch + row) {
                dst.copy_from_slice(src);
            }
        }
    });
    Ok(surface)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pointer drawn into a picture lands with its hot spot on the point
    /// and is blended; what falls outside is clipped.
    #[test]
    fn a_pointer_is_drawn_into_a_picture() {
        let img = PointerImage { width: 2, height: 2, hot_x: 1, hot_y: 1,
                                 rgba: vec![255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 0, 128], hi: None };
        let mut px = vec![0x00FF_FFFF; 9];
        draw_pointer_into(&mut px, 3, 3, &img, (1, 1));
        assert_eq!(px[0], 0x00FF_0000, "the top-left pel, opaque red");
        assert_eq!(px[1], 0x00FF_FFFF, "a transparent pel");
        assert_eq!(px[4], 0x007F_FF7F, "half green over white");
        draw_pointer_into(&mut px, 3, 3, &img, (0, 0));
        assert_eq!(px[0], 0x007F_8000, "clipped at the edge: half green over the red pel");
    }

    /// A 2 × 1 pointer, red and clear, its hot spot on the clear pel.
    fn red_and_clear(hi: Option<Arc<super::super::surface::HostImage>>) -> PointerImage {
        PointerImage { width: 2, height: 1, hot_x: 1, hot_y: 0, rgba: vec![255, 0, 0, 255, 9, 9, 9, 0], hi }
    }

    /// Where the window's points are the display's pixels (X11), one
    /// picture, as large as the pels; where the system enlarges the window
    /// (Wayland), one as large in points and one in the display's pixels.
    #[test]
    fn cursors_are_as_large_as_the_pels_beside_them() {
        let img = red_and_clear(None);
        let (one, hot, sharp) = cursor_pictures(&img, CursorScale::of(1.0, 1.0));
        assert_eq!((one.rgba, hot, sharp), (img.rgba.clone(), (1, 0), None), "scale 1: the pels themselves");
        let (x11, hot, sharp) = cursor_pictures(&img, CursorScale::of(2.0, 1.0));
        assert_eq!((x11.width, x11.height, hot, sharp), (4, 2, (2, 0), None));
        let red = [255, 0, 0, 255];
        assert_eq!(x11.rgba[..16], [red, red, [0; 4], [0; 4]].concat(), "whole pels stay sharp");
        let (wayland, hot, sharp) = cursor_pictures(&img, CursorScale::of(2.0, 2.0));
        assert_eq!((wayland.width, wayland.height, hot), (2, 1, (1, 0)));
        assert_eq!(sharp, Some(x11));
        // Scale 1 asked for on a display of 2: half as large.
        let (half, hot, sharp) = cursor_pictures(&img, CursorScale::of(1.0, 2.0));
        assert_eq!((half.width, half.height, hot, sharp.map(|p| p.width)), (1, 1, (0, 0), Some(2)));
        assert_eq!(half.rgba, [255, 0, 0, 128], "the mean of red and nothing is half a red");
    }

    /// A larger picture is taken where the pels would be enlarged.
    #[test]
    fn cursors_take_the_larger_picture() {
        let hi = super::super::surface::HostImage { w: 4, h: 2, argb: vec![0xFF00_00FF; 8] };
        let img = red_and_clear(Some(Arc::new(hi)));
        let blue = [0, 0, 255, 255];
        assert_eq!(picture_at(&img, 2, 1).rgba, img.rgba, "not at its own size");
        assert_eq!(picture_at(&img, 3, 2).rgba, blue.repeat(6), "reduced");
        assert_eq!(picture_at(&img, 4, 2).rgba, blue.repeat(8), "as it is");
        assert_eq!(picture_at(&img, 8, 4).rgba, blue.repeat(32), "enlarged");
    }

    /// The pack's pointers all have a larger picture, of the same shape.
    #[test]
    fn the_packs_pointers_have_larger_pictures() {
        let all = super::super::assets::wait_frames().iter().cloned()
            .chain([SystemPointer::Arrow, SystemPointer::Text, SystemPointer::Move, SystemPointer::SizeNwse, SystemPointer::SizeNesw,
                    SystemPointer::SizeWe, SystemPointer::SizeNs, SystemPointer::Illegal].map(|p| super::super::assets::pointer(p).unwrap()));
        for (i, img) in all.enumerate() {
            let small = PointerImage { hi: None, ..(*img).clone() };
            assert_eq!(img.hi.as_ref().map(|h| (h.w, h.h)), Some((64, 64)), "pointer {i}");
            // Reduced, the larger one is the smaller one but for the edges.
            let hi = img.hi.as_ref().unwrap();
            let large = PointerImage { width: 64, height: 64, hot_x: 0, hot_y: 0, hi: None,
                rgba: hi.argb.iter().flat_map(|p| { let [a, r, g, b] = p.to_be_bytes(); [r, g, b, a] }).collect() };
            let reduced = picture_at(&large, 32, 32);
            let far = reduced.rgba.iter().zip(&small.rgba).skip(3).step_by(4).filter(|&(a, b)| a.abs_diff(*b) > 96).count();
            assert!(far < 32, "pointer {i}: {far} pels of another alpha");
        }
    }

    /// The wait pointer's frames: every one decodes with the first one's
    /// hot spot, and the frames go round.
    #[test]
    fn the_wait_pointer_is_animated() {
        let frames = super::super::assets::wait_frames();
        assert_eq!(frames.len(), 23, "Breeze's 23 frames");
        assert!(frames.iter().all(|f| (f.hot_x, f.hot_y) == (frames[0].hot_x, frames[0].hot_y)));
        assert!(frames.windows(2).all(|w| w[0].rgba != w[1].rgba), "each frame its own");
        assert_eq!((next_wait_frame(0, 23), next_wait_frame(22, 23), next_wait_frame(0, 0)), (1, 0, 0));
    }

    #[test]
    fn system_pointers_map_to_sdl_cursors_of_the_same_kind() {
        assert_eq!(SystemPointer::Arrow.sdl_cursor() as u32, SystemCursor::Arrow as u32);
        assert_eq!(SystemPointer::Text.sdl_cursor() as u32, SystemCursor::IBeam as u32);
        assert_eq!(SystemPointer::Wait.sdl_cursor() as u32, SystemCursor::Wait as u32);
        assert_eq!(SystemPointer::Move.sdl_cursor() as u32, SystemCursor::SizeAll as u32);
        assert_eq!(SystemPointer::SizeNwse.sdl_cursor() as u32, SystemCursor::SizeNWSE as u32);
        assert_eq!(SystemPointer::SizeNesw.sdl_cursor() as u32, SystemCursor::SizeNESW as u32);
        assert_eq!(SystemPointer::SizeWe.sdl_cursor() as u32, SystemCursor::SizeWE as u32);
        assert_eq!(SystemPointer::SizeNs.sdl_cursor() as u32, SystemCursor::SizeNS as u32);
        assert_eq!(SystemPointer::Illegal.sdl_cursor() as u32, SystemCursor::No as u32);
    }
}

#[cfg(test)]
mod pointer_fit_tests {
    /// Round eight P11: a pointer over 128 pels is scaled to fit, not
    /// replaced by the arrow.
    #[test]
    fn a_large_pointer_is_scaled_to_fit() {
        // 256 x 128, its left half red, its right half blue; hot spot (200, 64).
        let (w, h) = (256u32, 128u32);
        let rgba: Vec<u8> = (0..w * h).flat_map(|i| if i % w < 128 { [255, 0, 0, 255] } else { [0, 0, 255, 255] }).collect();
        let (nw, nh, hx, hy, out) = super::fit_pointer(w, h, 200, 64, &rgba, 128);
        assert_eq!((nw, nh, hx, hy), (128, 64, 100, 32));
        assert_eq!(out.len(), (128 * 64 * 4) as usize);
        assert_eq!(&out[0..4], &[255, 0, 0, 255], "left still red");
        assert_eq!(&out[(127 * 4)..(128 * 4)], &[0, 0, 255, 255], "right still blue");
        let (sw, sh, _, _, same) = super::fit_pointer(2, 1, 0, 0, &[1; 8], 128);
        assert_eq!((sw, sh, same.len()), (2, 1, 8), "a small one unchanged");
    }
}
