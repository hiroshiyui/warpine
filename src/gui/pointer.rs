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
}

impl HostPointer {
    pub fn new(mouse: MouseUtil) -> Self {
        HostPointer { mouse, system: HashMap::new(), image: None,
                      shown: Some(PointerShape::System(SystemPointer::Arrow)),
                      wait: Vec::new(), frame: 0, next_frame: None }
    }

    /// Show `shape`, or hide the cursor for `None`. A cursor SDL cannot
    /// create (the `dummy` video driver has none) leaves the old one: the
    /// program does not notice.
    pub fn apply(&mut self, shape: Option<PointerShape>) {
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
