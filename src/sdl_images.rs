// SPDX-License-Identifier: GPL-3.0-or-later

//! The one SDL call the safe `sdl3` API lacks and the GUI needs
//! (`src/gui` is free of `unsafe`, ADR-0159 addendum of round eighty-two):
//! a picture's other sizes, from which SDL takes a cursor's for the
//! display it is on.

use sdl3::surface::Surface;

/// Give `surface` the same picture at another size. `'static`: a surface
/// with pixels of its own, as SDL keeps `image` past the borrow (one on
/// borrowed pixels would outlive them).
pub fn add_alternate(surface: &mut Surface<'static>, image: &Surface<'static>) -> Result<(), sdl3::Error> {
    // SAFETY: both pointers are those of live surfaces, which their safe
    // owners, borrowed here, keep until this returns. SDL changes `surface`
    // (borrowed mutably) and counts a reference of its own to `image`,
    // released with `surface`; the pixels of both are SDL's and go with the
    // last reference. The surfaces are of this thread (they are not `Send`).
    let is_added = unsafe { sdl3::sys::surface::SDL_AddSurfaceAlternateImage(surface.raw(), image.raw()) };
    if is_added { Ok(()) } else { Err(sdl3::get_error()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sdl3::pixels::PixelFormat;

    /// The picture stays with the surface when its first owner is gone.
    #[test]
    fn a_surface_keeps_its_other_sizes() {
        let mut s = Surface::new(8, 8, PixelFormat::RGBA32).expect("a surface");
        let larger = Surface::new(16, 16, PixelFormat::RGBA32).expect("a larger one");
        add_alternate(&mut s, &larger).expect("added");
        drop(larger);
        assert_eq!((s.width(), s.height()), (8, 8));
        // SAFETY: a live surface, looked at only.
        assert!(unsafe { sdl3::sys::surface::SDL_SurfaceHasAlternateImages(s.raw()) });
    }
}
