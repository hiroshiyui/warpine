//! Window shadows (ADR-0195): a soft shadow under each top-level window
//! that is neither maximized nor minimized, frames, dialogs and menus
//! alike, drawn by the compositor only. The shadow lies outside the window:
//! its pels and the pointer's hit tests are the window's own, unchanged.
//!
//! The shadow is the window's box moved [`DX`] right and [`DY`] down, its
//! blurred by a Gaussian ([`SIZE`] pels, three standard deviations): darkness
//! [`ALPHA`] well inside it, half that at its edge, falling smoothly to
//! nothing. The box itself is
//! left alone: the window covers it. Every compositor draws it from
//! [`alpha_at`]: the CPU paths pel by pel ([`draw`]), the texture paths as
//! nine slices of one small picture ([`slices`], [`slice_places`]) whose
//! stretched middle row and column hold the same darkness, so all of them
//! give the same pels.

use super::damage::Rect;

/// How far the shadow reaches past the moved box, in pels.
pub const SIZE: i32 = crate::desktop::proto::SHADOW_SIZE;
/// How far the shadow is moved right (light from the upper left).
pub const DX: i32 = crate::desktop::proto::SHADOW_DX;
/// How far the shadow is moved down.
pub const DY: i32 = crate::desktop::proto::SHADOW_DY;
/// The darkness (of 255) where the shadow is strongest.
pub const ALPHA: u32 = 0x48;

/// How the compositor shades an item (protocol 23's `Item::shadow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Cast {
    /// No shadow: a maximized or minimized frame, the desktop, the Task
    /// Bar, the LaunchPad.
    #[default]
    None = 0,
    /// One shadow under the item's whole box (a frame, a pull-down).
    Whole = 1,
    /// One under each painted part, shading as one group (a pop-up menu
    /// and its cascades).
    Parts = 2,
    /// A frame's open menu: one box, grouped with the frame's other open
    /// menus drawn right after it (its pull-down and cascades).
    Menu = 3,
}

impl Cast {
    pub fn from_byte(b: u8) -> Option<Cast> {
        match b { 0 => Some(Cast::None), 1 => Some(Cast::Whole), 2 => Some(Cast::Parts), 3 => Some(Cast::Menu), _ => None }
    }

    /// The boxes casting the shadow of an item whose painted parts are
    /// `parts` (desktop pels).
    pub fn boxes(self, parts: &[Rect]) -> Vec<Rect> {
        match self {
            Cast::None => Vec::new(),
            Cast::Whole | Cast::Menu => parts.iter().copied().reduce(|a, b| a.union(&b)).into_iter().collect(),
            Cast::Parts => parts.iter().copied().filter(|r| !r.is_empty()).collect(),
        }
    }
}

/// Everything box `b`'s shadow darkens (and `b` itself).
pub fn extent(b: Rect) -> Rect {
    if b.is_empty() { return Rect::EMPTY; }
    Rect::new(b.x0.min(b.x0 + DX - SIZE), b.y0.min(b.y0 + DY - SIZE), b.x1 + DX + SIZE, b.y1 + DY + SIZE)
}

/// `r` grown by the shadow of every box in it: the damage a change of a
/// shadowed item's box makes.
pub fn grown(r: Rect) -> Rect {
    if r.is_empty() { r } else { r.union(&extent(r)) }
}

/// The blur's standard deviation, in pels: the shadow fades over three of
/// them, [`SIZE`].
const SIGMA: f64 = SIZE as f64 / 3.0;

/// The error function (Abramowitz and Stegun 7.1.26, error below 1.5e-7):
/// the same digits on every path, so every compositor rounds alike.
fn erf(x: f64) -> f64 {
    let t = 1.0 / (1.0 + 0.327_591_1 * x.abs());
    let p = t * (0.254_829_592 + t * (-0.284_496_736 + t * (1.421_413_741 + t * (-1.453_152_027 + t * 1.061_405_429))));
    let v = 1.0 - p * (-x * x).exp();
    if x < 0.0 { -v } else { v }
}

/// How much of a Gaussian blur of the span `[lo, hi)` reaches `v`: 1 deep
/// inside it, ½ at its edges, falling smoothly to 0 outside.
fn blurred(lo: i32, hi: i32, v: f64) -> f64 {
    let k = 1.0 / (SIGMA * std::f64::consts::SQRT_2);
    0.5 * (erf((v - f64::from(lo)) * k) - erf((v - f64::from(hi)) * k))
}

/// The darkness (of 255) box `b` casts at desktop point `(x, y)` (pels,
/// fractional: a pixel's centre at a scale); 0 inside `b`. The moved box
/// blurred by a Gaussian (the maintainer, 2026-12-12: a flat band along
/// the edges, sharply cut, made dark edges): smooth everywhere, its
/// corners round by themselves, nothing past [`SIZE`] from the moved box.
pub fn alpha_at(b: Rect, x: f64, y: f64) -> u32 {
    if x >= f64::from(b.x0) && x < f64::from(b.x1) && y >= f64::from(b.y0) && y < f64::from(b.y1) {
        return 0;
    }
    let (sx0, sy0, sx1, sy1) = (b.x0 + DX, b.y0 + DY, b.x1 + DX, b.y1 + DY);
    let reach = f64::from(SIZE);
    if x < f64::from(sx0) - reach || x > f64::from(sx1) + reach || y < f64::from(sy0) - reach || y > f64::from(sy1) + reach {
        return 0;
    }
    (f64::from(ALPHA) * blurred(sx0, sx1, x) * blurred(sy0, sy1, y)).round() as u32
}

/// The darkness a group of boxes casts at `(x, y)`: the darkest of their
/// shadows, not their sum (the maintainer, 2026-12-12: a menu's and its
/// cascade's shadows overlapping made a darker corner), and nothing under
/// any of them.
pub fn group_alpha_at(boxes: &[Rect], x: f64, y: f64) -> u32 {
    let mut a = 0;
    for &b in boxes {
        let here = alpha_at(b, x, y);
        if here == 0 && x >= f64::from(b.x0) && x < f64::from(b.x1) && y >= f64::from(b.y0) && y < f64::from(b.y1) {
            return 0;
        }
        a = a.max(here);
    }
    a
}

/// Everything a group's shadow darkens.
pub fn group_extent(boxes: &[Rect]) -> Rect {
    boxes.iter().fold(Rect::EMPTY, |r, &b| if r.is_empty() { extent(b) } else { r.union(&extent(b)) })
}

/// `boxes` cut to what can shade `screen`: each box intersected with the
/// screen grown by the shadow's whole reach ([`MARGIN`]). An edge farther
/// off than that changes no pel of the screen (its blur there is whole),
/// so the shadow drawn is the same; what is built for it is bounded by the
/// screen (code review, round four: a desktop client's part of 2^24 pels
/// made the server build a picture of gigabytes).
pub fn clip_boxes(boxes: &[Rect], screen: Rect) -> Vec<Rect> {
    let area = Rect::new(screen.x0 - MARGIN, screen.y0 - MARGIN, screen.x1 + MARGIN, screen.y1 + MARGIN);
    boxes.iter().map(|b| b.intersect(&area)).filter(|b| !b.is_empty()).collect()
}

/// `pel` darkened by `alpha` (of 255), as blending black over it does.
pub fn darken(pel: u32, alpha: u32) -> u32 {
    let k = 255 - alpha.min(255);
    let ch = |s: u32| ((((pel >> s) & 0xFF) * k + 127) / 255) << s;
    (pel & 0xFF00_0000) | ch(16) | ch(8) | ch(0)
}

/// Darken the pixels of `buf` (rows `buf_w` long, host pixels at `dp`
/// pels each, its top-left at pel `origin`) that box `b`'s shadow falls
/// on, inside pel rectangle `clip`.
pub fn draw(buf: &mut [u32], buf_w: usize, dp: f64, origin: (i32, i32), b: Rect, clip: Rect) {
    draw_group(buf, buf_w, dp, origin, &[b], clip);
}

/// [`draw`] for a group of boxes shading as one ([`group_alpha_at`]).
pub fn draw_group(buf: &mut [u32], buf_w: usize, dp: f64, origin: (i32, i32), boxes: &[Rect], clip: Rect) {
    draw_faded(buf, buf_w, dp, origin, boxes, clip, super::effects::OPAQUE);
}

/// [`draw_group`] for a window of `opacity` (of 255; ADR-0216): its shadow
/// is as much lighter.
pub fn draw_faded(buf: &mut [u32], buf_w: usize, dp: f64, origin: (i32, i32), boxes: &[Rect], clip: Rect, opacity: u32) {
    let area = group_extent(boxes).intersect(&clip);
    if area.is_empty() || buf_w == 0 { return; }
    let rows = buf.len() / buf_w;
    // The host pixels whose centres lie in `area`.
    let px = |v: i32, o: i32| (f64::from(v - o) * dp).round().max(0.0) as usize;
    let (hx0, hy0) = (px(area.x0, origin.0), px(area.y0, origin.1));
    let (hx1, hy1) = (px(area.x1, origin.0).min(buf_w), px(area.y1, origin.1).min(rows));
    for hy in hy0..hy1 {
        let y = f64::from(origin.1) + (hy as f64 + 0.5) / dp;
        for hx in hx0..hx1 {
            let x = f64::from(origin.0) + (hx as f64 + 0.5) / dp;
            let a = (group_alpha_at(boxes, x, y) * opacity + 127) / 255;
            if a > 0 {
                let i = hy * buf_w + hx;
                buf[i] = darken(buf[i], a);
            }
        }
    }
}

/// The shadow of an open menu's levels while they fade in (ADR-0216), as
/// groups each to be drawn with an opacity: `levels` are their boxes and
/// how opaque each is, the menu itself first. The shadow goes over from
/// that of the levels at rest to that of them all, so nothing jumps as a
/// level opens or comes to rest. At rest it is the one group. A level is
/// never denser than the one it opened from.
pub fn menu_groups(levels: &[(Rect, u32)]) -> Vec<(Vec<Rect>, u32)> {
    let mut dense: Vec<u32> = levels.iter().scan(super::effects::OPAQUE, |least, l| { *least = l.1.min(*least); Some(*least) }).collect();
    dense.push(0);
    (0..levels.len()).filter(|&i| dense[i] > dense[i + 1])
        .map(|i| (levels[..=i].iter().map(|l| l.0).collect(), dense[i] - dense[i + 1])).collect()
}

/// [`draw_faded`] for an open menu's `levels` ([`menu_groups`]).
pub fn draw_menus(buf: &mut [u32], buf_w: usize, dp: f64, origin: (i32, i32), levels: &[(Rect, u32)], clip: Rect) {
    for (boxes, opacity) in menu_groups(levels) { draw_faded(buf, buf_w, dp, origin, &boxes, clip, opacity); }
}

/// A group's shadow as one ARGB picture at `dp` (the texture paths' way
/// for groups of several boxes): where it goes on the desktop (pels), its
/// size in pixels and its pixels, each the darkness [`draw_group`] gives
/// the desktop pixel it lands on.
pub fn group_picture(boxes: &[Rect], dp: f64) -> (Rect, (u32, u32), Vec<u32>) {
    let ext = group_extent(boxes);
    let g = |v: i32| (f64::from(v) * dp).round() as i64;
    let (w, h) = ((g(ext.x1) - g(ext.x0)).max(0) as u32, (g(ext.y1) - g(ext.y0)).max(0) as u32);
    let (hx0, hy0) = (g(ext.x0), g(ext.y0));
    let px = (0..u64::from(w) * u64::from(h)).map(|i| {
        let (hx, hy) = (hx0 + (i % u64::from(w)) as i64, hy0 + (i / u64::from(w)) as i64);
        group_alpha_at(boxes, (hx as f64 + 0.5) / dp, (hy as f64 + 0.5) / dp) << 24
    }).collect();
    (ext, (w, h), px)
}

/// The side, in pels, of the box [`slices`] draws its picture for: wide
/// enough that its middle column lies inside the box and [`SIZE`] inside
/// the moved box from both its edges, where the blur no longer depends on
/// the column (and likewise the middle row), and that each slice is at
/// least `2 * SIZE` (six deviations) from the far edge, which then makes
/// no difference to the rounded darkness.
const SLICE_BOX: i32 = 3 * SIZE + 2;
/// The narrowest box drawn in slices (see [`SLICE_BOX`]).
const SLICE_MIN: i32 = 3 * SIZE;
/// The picture's margin around the box: the whole reach of the shadow.
const MARGIN: i32 = SIZE + if DX > DY { DX } else { DY };
/// Where the slices' edges lie in the picture, in pels from its left (or
/// top), for a shadow moved `d` that way: the middle slice is where the
/// blur across it is whole.
fn cuts(d: i32) -> [i32; 4] {
    let side = 2 * MARGIN + SLICE_BOX;
    [0, MARGIN + d + SIZE, MARGIN + SLICE_BOX + d - SIZE, side]
}

/// The shadow of a small box as ARGB pixels at `dp` (black, the alpha its
/// darkness), for nine-slice drawing under any box: `(side in pixels,
/// pixels)`. Its slices are [`slice_places`]' sources.
pub fn slices(dp: f64) -> (u32, Vec<u32>) {
    let side_pels = 2 * MARGIN + SLICE_BOX;
    let side = (f64::from(side_pels) * dp).round().max(1.0) as u32;
    let b = Rect::at(MARGIN, MARGIN, SLICE_BOX, SLICE_BOX);
    let px = (0..side * side).map(|i| {
        let (x, y) = (f64::from(i % side) + 0.5, f64::from(i / side) + 0.5);
        alpha_at(b, x / dp, y / dp) << 24
    }).collect();
    (side, px)
}

/// Where [`slices`]' nine slices go under box `b`: `(source, destination)`
/// pairs, the source in the picture's pels (multiply by the scale for its
/// pixels), the destination on the desktop. Empty when `b` is too small
/// for slices (under `3 * SIZE` pels across): the texture paths draw
/// it as a picture of its own then ([`group_picture`]).
pub fn slice_places(b: Rect) -> Vec<(Rect, Rect)> {
    let (sx, sy) = (cuts(DX), cuts(DY));
    let side = sx[3];
    let (left, right) = (sx[1], side - sx[2]);
    let (top, bottom) = (sy[1], side - sy[2]);
    let ext = Rect::new(b.x0 - MARGIN, b.y0 - MARGIN, b.x1 + MARGIN, b.y1 + MARGIN);
    if b.width() < SLICE_MIN || b.height() < SLICE_MIN
        || ext.width() < left + right + 1 || ext.height() < top + bottom + 1 { return Vec::new(); }
    let dx = [ext.x0, ext.x0 + left, ext.x1 - right, ext.x1];
    let dy = [ext.y0, ext.y0 + top, ext.y1 - bottom, ext.y1];
    let mut out = Vec::with_capacity(9);
    for j in 0..3 {
        for i in 0..3 {
            out.push((Rect::new(sx[i], sy[j], sx[i + 1], sy[j + 1]), Rect::new(dx[i], dy[j], dx[i + 1], dy[j + 1])));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shadow_is_strongest_at_the_moved_edge_and_fades_out() {
        let b = Rect::at(100, 100, 200, 100);
        assert_eq!(alpha_at(b, 150.5, 150.5), 0, "under the box: the window covers it");
        let edge = alpha_at(b, 150.5, 200.5);
        let near = alpha_at(b, 150.5, f64::from(200 + DY) + 1.5);
        let far = alpha_at(b, 150.5, f64::from(200 + DY + SIZE / 2) + 0.5);
        assert!(ALPHA > edge && edge > near && near > far && far > 0, "{edge} {near} {far}");
        // No flat band: each pel down from the edge lighter than the last.
        let col: Vec<u32> = (0..SIZE + DY).map(|k| alpha_at(b, 150.5, 200.5 + f64::from(k))).collect();
        assert!(col.windows(2).all(|w| w[0] >= w[1]) && col[0] > col[2], "{col:?}");
        assert_eq!(alpha_at(b, 150.5, f64::from(200 + DY + SIZE) + 0.5), 0, "beyond its reach");
        assert!(alpha_at(b, 150.5, 98.5) < alpha_at(b, 150.5, 202.5), "lighter above: moved down");
        assert!(alpha_at(b, 98.5, 150.5) < alpha_at(b, 301.5, 150.5), "lighter left: moved right");
    }

    #[test]
    fn drawing_darkens_around_the_box_not_inside_it() {
        let (w, h) = (100usize, 80usize);
        let mut buf = vec![0x00FF_FFFF; w * h];
        let b = Rect::at(20, 20, 40, 30);
        draw(&mut buf, w, 1.0, (0, 0), b, Rect::at(0, 0, w as i32, h as i32));
        assert_eq!(buf[30 * w + 30], 0x00FF_FFFF, "inside the box");
        assert!(buf[(50 + 1) * w + 40] < 0x00FF_FFFF, "below the box");
        assert_eq!(buf[79 * w + 99], 0x00FF_FFFF, "far away");
        assert!(extent(b).contains(&Rect::at(10, 14, 64, 52)));
    }

    /// The nine slices give each pel the darkness `alpha_at` gives it, so
    /// the texture compositors draw what the CPU ones do.
    #[test]
    fn the_slices_reproduce_the_shadow_pel_for_pel() {
        let (side, px) = slices(1.0);
        for b in [Rect::at(50, 40, 120, 70), Rect::at(10, 10, 54, 54), Rect::at(3, 7, 55, 300), Rect::at(0, 0, 640, 480)] {
            for (src, dst) in slice_places(b) {
                for y in dst.y0..dst.y1 {
                    for x in dst.x0..dst.x1 {
                        // Nearest sampling of the stretched slice.
                        let fx = src.x0 + ((x - dst.x0) as i64 * src.width() as i64 / dst.width() as i64) as i32;
                        let fy = src.y0 + ((y - dst.y0) as i64 * src.height() as i64 / dst.height() as i64) as i32;
                        let a = px[(fy as u32 * side + fx as u32) as usize] >> 24;
                        assert_eq!(a, alpha_at(b, f64::from(x) + 0.5, f64::from(y) + 0.5), "{b:?} at ({x}, {y})");
                    }
                }
            }
        }
        assert!(slice_places(Rect::at(0, 0, 53, 200)).is_empty(), "too narrow for slices");
    }

    /// Overlapping shadows of one group darken no more than the darkest
    /// of them: no darker corner where a menu meets its cascade.
    #[test]
    fn a_group_shades_once() {
        let (menu, cascade) = (Rect::at(20, 20, 40, 30), Rect::at(60, 30, 40, 30));
        let (w, h) = (140usize, 110usize);
        let mut together = vec![0x00FF_FFFF; w * h];
        draw_group(&mut together, w, 1.0, (0, 0), &[menu, cascade], Rect::at(0, 0, w as i32, h as i32));
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f64 + 0.5, y as f64 + 0.5);
                let darkest = alpha_at(menu, fx, fy).max(alpha_at(cascade, fx, fy));
                let inside = [menu, cascade].iter().any(|b| b.contains(&Rect::at(x as i32, y as i32, 1, 1)));
                assert_eq!(together[y * w + x], if inside { 0x00FF_FFFF } else { darken(0x00FF_FFFF, darkest) }, "({x}, {y})");
            }
        }
        let (ext, (pw, ph), px) = group_picture(&[menu, cascade], 1.0);
        assert_eq!(ext, group_extent(&[menu, cascade]));
        let at = |x: i32, y: i32| px[((y - ext.y0) as u32 * pw + (x - ext.x0) as u32) as usize] >> 24;
        assert_eq!(at(62, 62), group_alpha_at(&[menu, cascade], 62.5, 62.5));
        assert_eq!((pw, ph), (ext.width() as u32, ext.height() as u32));
    }

    /// A huge box is cut to the screen's reach, and the shadow it casts on
    /// the screen is the same.
    #[test]
    fn huge_boxes_are_cut_to_the_screens_reach() {
        let screen = Rect::at(0, 0, 200, 100);
        let huge = Rect::new(-(1 << 24), 50, 1 << 24, 60);
        let cut = clip_boxes(&[huge, Rect::at(5000, 5000, 10, 10)], screen);
        assert_eq!(cut.len(), 1, "a box out of reach casts nothing here");
        let (_, (w, h), _) = group_picture(&cut, 1.0);
        assert!(w <= 200 + 4 * MARGIN as u32 && h <= 100 + 4 * MARGIN as u32, "{w} x {h}");
        for (x, y) in [(0.5, 70.5), (100.5, 65.5), (199.5, 40.5)] {
            assert_eq!(group_alpha_at(&cut, x, y), group_alpha_at(&[huge], x, y), "({x}, {y})");
        }
    }

    #[test]
    fn cast_kinds_give_their_boxes() {
        let parts = [Rect::at(0, 0, 10, 10), Rect::at(10, 0, 10, 5)];
        assert!(Cast::None.boxes(&parts).is_empty());
        assert_eq!(Cast::Whole.boxes(&parts), vec![Rect::at(0, 0, 20, 10)]);
        assert_eq!(Cast::Parts.boxes(&parts), parts.to_vec());
        assert_eq!(Cast::Menu.boxes(&parts), vec![Rect::at(0, 0, 20, 10)]);
        assert_eq!(Cast::from_byte(4), None);
    }
}
