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
// colour cursor built from its RGBA image.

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
    /// The same picture larger (a system icon's 64-pel render), drawn in
    /// its place at a display scale (HiDPI step 5); never sent to the
    /// desktop server or shown as the host cursor.
    pub hi: Option<Arc<super::surface::HostImage>>,
}

/// What the host cursor shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PointerShape {
    System(SystemPointer),
    Image(Arc<PointerImage>),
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
}

impl HostPointer {
    pub fn new(mouse: MouseUtil) -> Self {
        HostPointer { mouse, system: HashMap::new(), image: None,
                      shown: Some(PointerShape::System(SystemPointer::Arrow)),
                      wait: Vec::new(), frame: 0, next_frame: None, touched: false }
    }

    /// Show `shape`, or hide the cursor for `None`. A cursor SDL cannot
    /// create (the `dummy` video driver has none) leaves the old one: the
    /// program does not notice.
    pub fn apply(&mut self, shape: Option<PointerShape>) {
        self.show(shape);
        if self.touched { self.mouse.show_cursor(false); }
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
                    let pack = super::assets::pointer(*sp).and_then(|img| color_cursor(&img)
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
                match color_cursor(img) {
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
        match self.shown.as_ref()? {
            PointerShape::Image(img) => Some(img.clone()),
            PointerShape::System(SystemPointer::Wait) if self.next_frame.is_some() =>
                super::assets::wait_frames().get(self.frame).cloned(),
            PointerShape::System(sp) => super::assets::pointer(*sp),
        }
    }

    /// Show the animated wait pointer's first frame; false when its frames
    /// cannot be made (the still pointer shows then).
    fn start_wait(&mut self) -> bool {
        if self.wait.is_empty() {
            let made: Result<Vec<_>, _> = super::assets::wait_frames().iter().map(|f| color_cursor(f)).collect();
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

/// An SDL colour cursor of `img`.
fn color_cursor(img: &PointerImage) -> Result<Cursor, sdl3::Error> {
    let mut surface = sdl3::surface::Surface::new(img.width, img.height, PixelFormat::RGBA32)?;
    let pitch = surface.pitch() as usize;
    let row = img.width as usize * 4;
    surface.with_lock_mut(|pixels| {
        for (y, src) in img.rgba.chunks_exact(row).take(img.height as usize).enumerate() {
            if let Some(dst) = pixels.get_mut(y * pitch..y * pitch + row) {
                dst.copy_from_slice(src);
            }
        }
    });
    Cursor::from_surface(surface, img.hot_x, img.hot_y)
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
