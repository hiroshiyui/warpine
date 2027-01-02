// SPDX-License-Identifier: GPL-3.0-or-later
//
// Per-frame drawing surfaces shared between the API threads and the GUI
// thread.
//
// PM drawing (GPI primitives, `WinFillRect`, built-in control painting) is
// rasterised on the calling API thread straight into the surface of the frame
// window it targets, so the result is visible to the application at once:
// `GpiQueryPel` reads it back and destination-dependent mix modes (XOR,
// invert…) combine with what is already there. The GUI thread only composites
// surfaces onto the desktop; the drawing call marks its frame dirty to tell it
// what changed.
//
// Locking: surfaces live in `WindowManager::surfaces` as `Arc<Mutex<Surface>>`.
// The window-manager lock may be held while a surface is locked, never the
// other way round, so drawing and compositing cannot deadlock.

use std::sync::{Arc, Mutex};

use super::damage::{Damage, Rect, fill_clipped};
use super::page_record::{PageItem, PageRecord};
use super::region::{self, FillRule, Region};
use super::font::{self, CjkRegion, FontSpec};
use super::glyph_transform;
use crate::loader::constants::{
    FM_AND, FM_DEFAULT, FM_INVERT, FM_LEAVEALONE, FM_MASKSRCNOT, FM_MERGENOTSRC, FM_MERGESRCNOT,
    FM_NOTCOPYSRC, FM_NOTMASKSRC, FM_NOTMERGESRC, FM_NOTXORSRC, FM_ONE, FM_OR, FM_OVERPAINT,
    FM_SUBTRACT, FM_XOR, FM_ZERO,
};

/// Colour of a newly allocated (never painted) surface, and what
/// [`DrawOp::Clear`] fills it with.
pub const SURFACE_BLANK: u32 = 0xFFFF_FFFF;

/// Only the colour channels take part in raster operations.
const RGB_MASK: u32 = 0x00FF_FFFF;

/// Text drawn with a mix other than overpaint has no anti-aliasing: a pel is
/// part of a glyph when its coverage reaches this value (half).
const MIX_TEXT_COVERAGE: u8 = 128;

/// Largest surface width or height. Sizes come from the guest
/// (`WinSetWindowPos`); this caps the allocation at 256 MiB.
pub const MAX_SURFACE_DIM: u32 = 8192;

/// Text positions are clamped to ± this, far outside any surface, so that
/// glyph arithmetic on guest-supplied coordinates cannot overflow.
const TEXT_COORD_LIMIT: i32 = 1 << 24;

/// Most glyphs one [`DrawOp::GlyphRun`] draws (the GPI string limit).
pub const MAX_RUN_GLYPHS: usize = 4096;

/// A solid line style for [`DrawOp::Line`].
pub const SOLID_LINE: u16 = 0xFFFF;

/// Widest stroke drawn, in pels. Widths come from the guest
/// (`GpiSetLineWidth`); this bounds the work per pel of a line.
pub const MAX_STROKE_WIDTH: u32 = 32;

/// Most points a program gives for one shape: a bracket with more fails.
/// Arcs are generated with far fewer.
pub const MAX_SHAPE_POINTS: usize = 8192;

/// Most points in one [`DrawOp::Shape`] or [`DrawOp::Figures`]; longer ones
/// are cut off. The outline of a wide line has a polygon for each of its
/// up to [`MAX_SHAPE_POINTS`] segments and joins.
pub const MAX_FIGURE_POINTS: usize = 16 * MAX_SHAPE_POINTS;

/// Widest boundary brush of a [`DrawOp::Figures`] (the geometric width of
/// `GpiStrokePath`), in pels; bounds the work per pel of the outline.
pub const MAX_BOUNDARY_WIDTH: u32 = 64;

/// Shape coordinates are clamped to ± this, far outside any surface, so the
/// rasteriser's arithmetic cannot overflow.
const SHAPE_COORD_LIMIT: i32 = 1 << 24;

/// An 8 × 8 area pattern repeated across the surface. Row `r` is the PM row
/// `origin.1 + r` (mod 8), bit 7 of a row its leftmost pel (`origin.0`).
/// Set bits take the foreground colour, clear bits the background colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pattern {
    pub rows: [u8; 8],
    pub fg: u32,
    pub bg: u32,
    pub origin: (i32, i32),
}

/// ARGB pel `s` over RGB pel `d`, source over: alpha 0 leaves `d`, 255
/// replaces it.
pub fn blend_over(s: u32, d: u32) -> u32 {
    let a = s >> 24;
    match a {
        0 => d,
        255 => s & 0x00FF_FFFF,
        _ => {
            let ch = |shift: u32| ((((s >> shift) & 0xFF) * a + ((d >> shift) & 0xFF) * (255 - a) + 127) / 255) << shift;
            ch(16) | ch(8) | ch(0)
        }
    }
}

impl Pattern {
    /// Every pel set.
    pub const SOLID_ROWS: [u8; 8] = [0xFF; 8];

    /// A solid pattern of `color`.
    pub fn solid(color: u32) -> Pattern {
        Pattern { rows: Self::SOLID_ROWS, fg: color, bg: color, origin: (0, 0) }
    }

    pub fn is_solid(&self) -> bool {
        self.rows == Self::SOLID_ROWS
    }

    /// Whether the pattern is set at PM `(x, y)`.
    pub fn bit(&self, x: i32, y: i32) -> bool {
        let r = (y as i64 - self.origin.1 as i64).rem_euclid(8) as usize;
        let c = (x as i64 - self.origin.0 as i64).rem_euclid(8);
        self.rows[r] & (0x80 >> c) != 0
    }

    /// The pattern's colour at PM `(x, y)`.
    pub fn color_at(&self, x: i32, y: i32) -> u32 {
        if self.bit(x, y) { self.fg } else { self.bg }
    }
}

/// How the inside of a [`DrawOp::Shape`] is painted: pattern pels that are
/// set with `mix` and the foreground colour, clear ones with `back_mix` and
/// the background colour (`None` leaves them alone).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AreaFill {
    pub pattern: Pattern,
    pub mix: Mix,
    pub back_mix: Option<Mix>,
}

/// How the outline of a [`DrawOp::Shape`] is drawn: `width` pels wide (a
/// square brush centred on the path), with the 16-pel repeating `style`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stroke {
    pub color: u32,
    pub mix: Mix,
    pub style: u16,
    pub width: u32,
}

/// Ternary raster operation `rop` (`ROP_*`) on pattern `p`, source `s` and
/// destination `d` (0x00RRGGBB): bit `(P<<2)|(S<<1)|D` of `rop` is the result
/// bit for that combination, applied to every bit of the pels.
pub fn rop3(rop: u8, p: u32, s: u32, d: u32) -> u32 {
    let mut out = 0;
    for i in 0..8 {
        if rop & (1 << i) != 0 {
            let pick = |bit: u32, v: u32| if i & bit != 0 { v } else { !v };
            out |= pick(4, p) & pick(2, s) & pick(1, d);
        }
    }
    out & RGB_MASK
}

/// A GPI foreground mix: how the source colour S combines with the
/// destination pel D (`FM_*` in `<pmgpi.h>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mix {
    Or, Overpaint, Xor, LeaveAlone, And, Subtract, MaskSrcNot, Zero,
    NotMergeSrc, NotXorSrc, Invert, MergeSrcNot, NotCopySrc, MergeNotSrc,
    NotMaskSrc, One,
}

impl Mix {
    /// The mix for an `FM_*` value; `None` for values that are not mix modes.
    pub fn from_fm(fm: u32) -> Option<Mix> {
        Some(match fm {
            FM_DEFAULT | FM_OVERPAINT => Mix::Overpaint,
            FM_OR          => Mix::Or,
            FM_XOR         => Mix::Xor,
            FM_LEAVEALONE  => Mix::LeaveAlone,
            FM_AND         => Mix::And,
            FM_SUBTRACT    => Mix::Subtract,
            FM_MASKSRCNOT  => Mix::MaskSrcNot,
            FM_ZERO        => Mix::Zero,
            FM_NOTMERGESRC => Mix::NotMergeSrc,
            FM_NOTXORSRC   => Mix::NotXorSrc,
            FM_INVERT      => Mix::Invert,
            FM_MERGESRCNOT => Mix::MergeSrcNot,
            FM_NOTCOPYSRC  => Mix::NotCopySrc,
            FM_MERGENOTSRC => Mix::MergeNotSrc,
            FM_NOTMASKSRC  => Mix::NotMaskSrc,
            FM_ONE         => Mix::One,
            _ => return None,
        })
    }

    /// Combine source colour `s` with destination pel `d` (both 0x00RRGGBB).
    pub fn apply(self, s: u32, d: u32) -> u32 {
        let v = match self {
            Mix::Or          => s | d,
            Mix::Overpaint   => s,
            Mix::Xor         => s ^ d,
            Mix::LeaveAlone  => d,
            Mix::And         => s & d,
            Mix::Subtract    => !s & d,
            Mix::MaskSrcNot  => s & !d,
            Mix::Zero        => 0,
            Mix::NotMergeSrc => !(s | d),
            Mix::NotXorSrc   => !(s ^ d),
            Mix::Invert      => !d,
            Mix::MergeSrcNot => s | !d,
            Mix::NotCopySrc  => !s,
            Mix::MergeNotSrc => !s | d,
            Mix::NotMaskSrc  => !(s & d),
            Mix::One         => !0,
        };
        v & RGB_MASK
    }
}

/// One drawing operation. Coordinates are PM coordinates of the surface:
/// origin at the bottom-left, y growing upwards, rectangle corners inclusive.
#[derive(Clone, Debug, PartialEq)]
pub enum DrawOp {
    /// Rectangle with corners `(x1, y1)` and `(x2, y2)` in any order; filled
    /// or outlined.
    Box { x1: i32, y1: i32, x2: i32, y2: i32, color: u32, fill: bool, mix: Mix },
    /// Line from `(x1, y1)` to `(x2, y2)`, both end points included, drawn
    /// with the 16-pel repeating `style` mask (MSB first; [`SOLID_LINE`]).
    Line { x1: i32, y1: i32, x2: i32, y2: i32, color: u32, mix: Mix, style: u16 },
    /// System-font text whose 16-px line box has its bottom at `y` (how the
    /// built-in controls place labels), with CJK characters from the `cjk`
    /// regional face (the codepage of the window's queue). Anti-aliased,
    /// overpaint.
    Text { x: i32, y: i32, text: String, color: u32, cjk: CjkRegion },
    /// A picture of `w × h` pels, its top row first, whose lower left corner
    /// is at `(x, y)`, over what is there: graphics programs' pictures.
    Pels { x: i32, y: i32, w: u32, h: u32, pels: Vec<u32> },
    /// Text in `font` with its baseline at `y` (the GPI convention).
    TextFont { x: i32, y: i32, text: String, color: u32, font: FontSpec, mix: Mix },
    /// Characters in `font` placed one by one (GPI text with increments,
    /// extra spacing, a direction, alignment, an angle or a shear): each
    /// glyph's origin on its baseline at PM `(x, y)`, its shape mapped by
    /// `matrix` (glyph-local `(u, v)`, y up → PM offsets; see
    /// [`glyph_transform::Matrix`]). With [`glyph_transform::IDENTITY`] the
    /// glyphs are the upright ones [`DrawOp::TextFont`] draws. At most
    /// [`MAX_RUN_GLYPHS`] glyphs are drawn.
    GlyphRun { glyphs: Vec<(char, i32, i32)>, color: u32, font: FontSpec, mix: Mix,
               matrix: glyph_transform::Matrix },
    /// One pel.
    Pel { x: i32, y: i32, color: u32, mix: Mix },
    /// A path through `points` (closed back to the first when `closed`),
    /// its inside painted with `fill` and its outline with `stroke`. Each
    /// pel is painted once: outline pels by the stroke, the inside (pel
    /// centres inside the polygon, even-odd, plus the outline's pels when
    /// there is no stroke) by the fill. Used for arcs, patterned areas and
    /// wide lines; a closed rectangle covers the same pels as [`DrawOp::Box`].
    Shape { points: Vec<(i32, i32)>, closed: bool, fill: Option<AreaFill>, stroke: Option<Stroke> },
    /// `shape` (a [`DrawOp::Shape`] or [`DrawOp::Figures`], drawn as it is
    /// in pels) with its points before they were rounded to pels (arcs',
    /// in PM coordinates), one list per figure: a surface at a display
    /// scale draws the shape again through these, smooth curves rather than
    /// the pels' polygons (ADR-0159 addenda). At most [`MAX_FIGURE_POINTS`]
    /// of them are used.
    Fine { shape: Box<DrawOp>, points: Vec<Vec<(f32, f32)>> },
    /// Several figures drawn as one area (GPI areas, paths, polygons):
    /// each a list of points, outlined back to its start when its flag is
    /// set. The inside of all of them together (each closed for the
    /// purpose) by `rule` (`None`: no inside), plus the pels a
    /// `boundary`-wide square brush covers along the outlines (0: none, and
    /// the inside leaves out the bottom and right edges), is painted with
    /// `fill`; the outlines with `stroke`. Each pel is painted once, the
    /// stroke winning. At most [`MAX_FIGURE_POINTS`] points in all.
    Figures {
        figures: Vec<(Vec<(i32, i32)>, bool)>,
        rule: Option<FillRule>,
        boundary: u32,
        fill: Option<AreaFill>,
        stroke: Option<Stroke>,
    },
    /// Raster-operation blit onto the `w` × `h` area with lower-left corner
    /// `(x, y)`: each pel becomes [`rop3`]`(rop, P, S, D)` with P the
    /// `pattern`'s colour at that pel. `src`
    /// holds the source pels bottom row first (`src[row * w + col]`); a
    /// `None` pel (outside the source) leaves the destination unchanged.
    /// Without `src`, S is 0 (for operations that ignore the source).
    /// `hi_src`: the source's host pixels, which a surface at a display
    /// scale takes for S in place of the pels (ADR-0159 addenda).
    Blit { x: i32, y: i32, w: u32, h: u32, src: Option<Vec<Option<u32>>>, rop: u8, pattern: Pattern,
           hi_src: Option<HostSource> },
    /// `w` × `h` ARGB pels (bottom row first, alpha in the high byte)
    /// blended over the surface, source over (icons with soft edges,
    /// ADR-0147 addendum). `hi`: the same picture larger, which a surface
    /// at a scale draws in host pixels (HiDPI step 5).
    BlitAlpha { x: i32, y: i32, w: u32, h: u32, argb: Vec<u32>, hi: Option<Arc<HostImage>> },
    /// Fill the whole surface with [`SURFACE_BLANK`].
    Clear,
    /// An anti-aliased shape of the built-in controls and pictograms
    /// (ADR-0140 addendum), blended over the pels by its coverage; never
    /// used for a program's GPI drawing, which stays pel-exact.
    Smooth { shape: SmoothShape, color: u32 },
}

/// The shapes [`DrawOp::Smooth`] draws, in PM coordinates of the surface
/// (y up) as real numbers: pel `(x, y)` covers `[x, x+1) × [y, y+1)`.
#[derive(Clone, Debug, PartialEq)]
pub enum SmoothShape {
    /// A filled disc.
    Disc { cx: f32, cy: f32, r: f32 },
    /// A ring `width` pels wide inside radius `r`.
    Ring { cx: f32, cy: f32, r: f32, width: f32 },
    /// A filled polygon (even-odd).
    Polygon(Vec<(f32, f32)>),
    /// A line `width` pels wide.
    Stroke { x1: f32, y1: f32, x2: f32, y2: f32, width: f32 },
}

/// Samples per pel side when [`DrawOp::Smooth`] measures coverage.
const SMOOTH_SAMPLES: i32 = 4;

impl SmoothShape {
    /// The shape with each point mapped by `point` and its radii and widths
    /// times `k` (a shape drawn at a scale, HiDPI).
    pub fn mapped(&self, point: impl Fn(f32, f32) -> (f32, f32), k: f32) -> SmoothShape {
        match *self {
            SmoothShape::Disc { cx, cy, r } => { let (cx, cy) = point(cx, cy); SmoothShape::Disc { cx, cy, r: r * k } }
            SmoothShape::Ring { cx, cy, r, width } => {
                let (cx, cy) = point(cx, cy);
                SmoothShape::Ring { cx, cy, r: r * k, width: width * k }
            }
            SmoothShape::Polygon(ref pts) => SmoothShape::Polygon(pts.iter().map(|&(x, y)| point(x, y)).collect()),
            SmoothShape::Stroke { x1, y1, x2, y2, width } => {
                let ((x1, y1), (x2, y2)) = (point(x1, y1), point(x2, y2));
                SmoothShape::Stroke { x1, y1, x2, y2, width: width * k }
            }
        }
    }

    /// The PM-coordinate box `(x0, y0, x1, y1)` (inclusive pels) it can touch.
    fn pel_box(&self) -> (i32, i32, i32, i32) {
        let (x0, y0, x1, y1) = match self {
            SmoothShape::Disc { cx, cy, r } | SmoothShape::Ring { cx, cy, r, .. } => (cx - r, cy - r, cx + r, cy + r),
            SmoothShape::Polygon(pts) => pts.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN),
                |(a, b, c, d), &(x, y)| (a.min(x), b.min(y), c.max(x), d.max(y))),
            SmoothShape::Stroke { x1, y1, x2, y2, width } => {
                let h = width / 2.0;
                (x1.min(*x2) - h, y1.min(*y2) - h, x1.max(*x2) + h, y1.max(*y2) + h)
            }
        };
        let clamp = |v: f32| v.clamp(-1.0e6, 1.0e6) as i32;
        (clamp(x0.floor()), clamp(y0.floor()), clamp(x1.ceil()), clamp(y1.ceil()))
    }

    /// Whether the point `(x, y)` lies inside.
    fn contains(&self, x: f32, y: f32) -> bool {
        match self {
            SmoothShape::Disc { cx, cy, r } => (x - cx).powi(2) + (y - cy).powi(2) <= r * r,
            SmoothShape::Ring { cx, cy, r, width } => {
                let d2 = (x - cx).powi(2) + (y - cy).powi(2);
                let inner = (r - width).max(0.0);
                d2 <= r * r && d2 >= inner * inner
            }
            SmoothShape::Polygon(pts) => {
                let mut inside = false;
                for i in 0..pts.len() {
                    let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                    if (a.1 > y) != (b.1 > y) && x < a.0 + (y - a.1) * (b.0 - a.0) / (b.1 - a.1) {
                        inside = !inside;
                    }
                }
                inside
            }
            SmoothShape::Stroke { x1, y1, x2, y2, width } => {
                let (dx, dy) = (x2 - x1, y2 - y1);
                let len2 = dx * dx + dy * dy;
                let t = if len2 > 0.0 { (((x - x1) * dx + (y - y1) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let (px, py) = (x1 + t * dx, y1 + t * dy);
                (x - px).powi(2) + (y - py).powi(2) <= (width / 2.0).powi(2)
            }
        }
    }

    /// The share of pel `(x, y)` it covers, 0–255.
    fn coverage(&self, x: i32, y: i32) -> u32 {
        let n = SMOOTH_SAMPLES;
        let mut hits = 0;
        for j in 0..n {
            for i in 0..n {
                let (sx, sy) = (x as f32 + (i as f32 + 0.5) / n as f32, y as f32 + (j as f32 + 0.5) / n as f32);
                if self.contains(sx, sy) { hits += 1; }
            }
        }
        (hits * 255 / (n * n)) as u32
    }
}

/// Blend `shape` in `color` into the top-row-first pixel buffer `buf`
/// (`buf_w` wide), its coordinates read as screen pels (y down): the
/// compositor's anti-aliased pictograms (ADR-0140 addendum). The top byte
/// of each pel is kept.
pub fn smooth_into(buf: &mut [u32], buf_w: usize, shape: &SmoothShape, color: u32) {
    let buf_h = (buf.len() / buf_w.max(1)) as i32;
    let (x0, y0, x1, y1) = shape.pel_box();
    for y in y0.max(0)..=y1.min(buf_h - 1) {
        for x in x0.max(0)..=x1.min(buf_w as i32 - 1) {
            let a = shape.coverage(x, y);
            if a == 0 { continue; }
            let i = y as usize * buf_w + x as usize;
            buf[i] = (buf[i] & !RGB_MASK) | blend(color & RGB_MASK, buf[i] & RGB_MASK, a);
        }
    }
}

/// `color` over `dst` at coverage `a` (0–255), per channel.
fn blend(color: u32, dst: u32, a: u32) -> u32 {
    let ch = |s: u32| {
        let (c, d) = ((color >> s) & 0xFF, (dst >> s) & 0xFF);
        ((c * a + d * (255 - a) + 127) / 255) << s
    };
    ch(16) | ch(8) | ch(0)
}

impl DrawOp {
    /// The pels it can reach, `(x0, y0, x1, y1)` inclusive, clipping
    /// aside; `None` for one that has no bounds of its own (text, whose
    /// size is the font's, and [`DrawOp::Clear`]).
    pub fn pel_bounds(&self) -> Option<(i32, i32, i32, i32)> {
        let around = |points: &mut dyn Iterator<Item = &(i32, i32)>, width: u32| {
            let r = (width / 2) as i32;
            points.fold(None, |b: Option<(i32, i32, i32, i32)>, &(x, y)| {
                let (x0, y0, x1, y1) = b.unwrap_or((x, y, x, y));
                Some((x0.min(x), y0.min(y), x1.max(x), y1.max(y)))
            }).map(|(x0, y0, x1, y1)| (x0.saturating_sub(r), y0.saturating_sub(r), x1.saturating_add(r), y1.saturating_add(r)))
        };
        let area = |x: i32, y: i32, w: u32, h: u32| {
            let end = |at: i32, len: u32| at.saturating_add(i32::try_from(len).unwrap_or(i32::MAX)).saturating_sub(1);
            (w > 0 && h > 0).then(|| (x, y, end(x, w), end(y, h)))
        };
        match self {
            DrawOp::Box { x1, y1, x2, y2, .. } | DrawOp::Line { x1, y1, x2, y2, .. } => around(&mut [(*x1, *y1), (*x2, *y2)].iter(), 1),
            DrawOp::Pel { x, y, .. } => Some((*x, *y, *x, *y)),
            DrawOp::Shape { points, stroke, .. } => around(&mut points.iter(), stroke.map_or(1, |s| s.width)),
            DrawOp::Fine { shape, .. } => shape.pel_bounds(),
            DrawOp::Figures { figures, boundary, stroke, .. } =>
                around(&mut figures.iter().flat_map(|(p, _)| p), stroke.map_or(1, |s| s.width).max(*boundary)),
            DrawOp::Blit { x, y, w, h, .. } | DrawOp::BlitAlpha { x, y, w, h, .. } | DrawOp::Pels { x, y, w, h, .. } => area(*x, *y, *w, *h),
            DrawOp::Text { .. } | DrawOp::TextFont { .. } | DrawOp::GlyphRun { .. } | DrawOp::Clear | DrawOp::Smooth { .. } => None,
        }
    }

    /// The same operation moved by `(dx, dy)` pels (saturating), patterns
    /// with it; [`DrawOp::Clear`] stays the whole surface. Used to draw a
    /// window's coordinates into the surface of the frame it lies in.
    pub fn translate(&mut self, dx: i32, dy: i32) {
        let mv = |p: &mut (i32, i32)| *p = (p.0.saturating_add(dx), p.1.saturating_add(dy));
        let mv_xy = |x: &mut i32, y: &mut i32| (*x, *y) = (x.saturating_add(dx), y.saturating_add(dy));
        let mv_fill = |f: &mut Option<AreaFill>| if let Some(f) = f { mv(&mut f.pattern.origin) };
        match self {
            DrawOp::Box { x1, y1, x2, y2, .. } | DrawOp::Line { x1, y1, x2, y2, .. } => {
                mv_xy(x1, y1);
                mv_xy(x2, y2);
            }
            DrawOp::Text { x, y, .. } | DrawOp::TextFont { x, y, .. } | DrawOp::Pel { x, y, .. } => mv_xy(x, y),
            DrawOp::GlyphRun { glyphs, .. } => {
                for (_, x, y) in glyphs { mv_xy(x, y); }
            }
            DrawOp::Shape { points, fill, .. } => {
                points.iter_mut().for_each(mv);
                mv_fill(fill);
            }
            DrawOp::Fine { shape, points } => {
                shape.translate(dx, dy);
                let (fx, fy) = (dx as f32, dy as f32);
                points.iter_mut().flatten().for_each(|p| { p.0 += fx; p.1 += fy; });
            }
            DrawOp::Figures { figures, fill, .. } => {
                for (points, _) in figures.iter_mut() { points.iter_mut().for_each(mv); }
                mv_fill(fill);
            }
            DrawOp::Blit { x, y, pattern, hi_src, .. } => {
                mv_xy(x, y);
                mv(&mut pattern.origin);
                if let Some(s) = hi_src { mv_xy(&mut s.x, &mut s.y); }
            }
            DrawOp::BlitAlpha { x, y, .. } | DrawOp::Pels { x, y, .. } => mv_xy(x, y),
            DrawOp::Clear => {}
            DrawOp::Smooth { shape, .. } => {
                let (fx, fy) = (dx as f32, dy as f32);
                match shape {
                    SmoothShape::Disc { cx, cy, .. } | SmoothShape::Ring { cx, cy, .. } => { *cx += fx; *cy += fy; }
                    SmoothShape::Polygon(pts) => pts.iter_mut().for_each(|p| { p.0 += fx; p.1 += fy; }),
                    SmoothShape::Stroke { x1, y1, x2, y2, .. } => { *x1 += fx; *y1 += fy; *x2 += fx; *y2 += fy; }
                }
            }
        }
    }
}

/// The pixels of one frame window's client area (0x00RRGGBB, top row first).
#[derive(Clone)]
pub struct Surface {
    pub buffer: Vec<u32>,
    pub width:  u32,
    pub height: u32,
    /// Bumped by every change to the pixels or size (`draw`, `put_row`,
    /// `resize`), so a compositor that caches the surface (one texture per
    /// window) can tell a moved window from a redrawn one. Writes to
    /// `buffer` from outside these methods do not bump it.
    generation: u64,
    /// Screen-space rectangles (top-first rows) covering every pel changed
    /// since the last [`Surface::take_changes`]; may be larger than what
    /// actually changed (text marks whole rows), never smaller. Changes far
    /// apart stay apart (a clock in one corner and a cursor in another do
    /// not damage the window between them), up to `MAX_DAMAGE_RECTS`.
    changed: Damage,
    /// A window surface's or bitmap's copy in host pixels at the session's
    /// dp (ADR-0159 step 2b, addenda 2026-12-09 and 2026-12-13); `None` at
    /// dp 1 and for bitmaps past their bound (`MAX_BITMAP_HOST_PX`).
    hires: Option<Box<HiRes>>,
    /// A scratch surface drawing at a display scale (`figures_at_scale`):
    /// its scale and its origin in the host pixels `(dp, ox, oy)`, so that
    /// area patterns and line styles keep their pel spacing, each bit
    /// `dp` host pixels (ADR-0159 addendum); `None` for every other surface.
    pel_space: Option<(f64, i32, i32)>,
    /// Test builds can record every operation applied, so tests can check
    /// what was drawn as well as the resulting pixels.
    #[cfg(test)]
    pub record: Option<Vec<DrawOp>>,
    /// A printer page's items, told of everything drawn (ADR-0239).
    page: Option<Box<PageRecord>>,
}

/// A surface's copy in host pixels (ADR-0159, addendum 2026-12-09). The
/// pels stay the surface's truth (what programs read back, what the VIO
/// console and others write directly); this copy is what a compositor
/// shows. Pel `i` covers host pixels `round(i·dp)` up to `round((i+1)·dp)`
/// (PM coordinates, from the bottom-left), so pels tile without gaps.
/// Boxes, pels, solid axis-aligned lines and text are drawn again at the
/// scale (crisp, one-pel lines `round(dp)` host pixels at the start of
/// their cells); every other operation, and every pel written past the
/// drawing operations, is enlarged from the pels it changed.
#[derive(Clone)]
pub struct HiRes {
    pub surface: Surface,
    dp: f64,
    /// The pels as this copy last took them: one that differs was written
    /// past the drawing operations and is enlarged when the copy is read.
    snapshot: Vec<u32>,
}

/// A blit's source in host pixels (ADR-0159 addenda): `image` spans the
/// target rectangle `(x, y, w, h)` (pels, PM, as the blit's own before any
/// clipping, which may be larger than the part drawn), stretched or
/// compressed to its host pixels: at a fractional scale a source's cells
/// and a target's can differ in size, and a stretched blit's always do.
/// Where the source rectangle passes its surface's edge, `image` is the
/// part on it, `(left, bottom)` host pixels into the `whole` rectangle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostSource {
    pub image: Arc<HostImage>,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub left: i64,
    pub bottom: i64,
    pub whole: (i64, i64),
}

/// The largest source rectangle, in host pixels a side, that a blit takes
/// from the host pixels: past it (a stretched blit whose source reaches far
/// off its surface) the pels are enlarged.
const MAX_HOST_SOURCE: i64 = 1 << 26;

/// A picture larger than the pels it is drawn as (HiDPI step 5): `w` ×
/// `h` ARGB pixels, top row first, alpha in the high byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostImage {
    pub w: u32,
    pub h: u32,
    pub argb: Vec<u32>,
}

/// `src` (`sw` × `sh` ARGB, top row first) resampled to `dw` × `dh`: each
/// pixel the alpha-weighted average of the source it covers, partly
/// covered pixels by their share (a smooth reduction; enlarging takes the
/// pixel under each).
pub fn resample_argb(src: &[u32], (sw, sh): (usize, usize), (dw, dh): (usize, usize)) -> Vec<u32> {
    resample_argb_part(src, (sw, sh), (dw, dh), (0..dw, 0..dh))
}

/// The part `cols` × `rows` (top row first) of [`resample_argb`]'s
/// result, computed alone: a picture partly off a surface is resampled
/// only where it lands (code review 2026-12-09: an item of 8192 pels at
/// dp 4 asked for gigabytes).
pub fn resample_argb_part(src: &[u32], (sw, sh): (usize, usize), (dw, dh): (usize, usize),
                          (cols, rows): (std::ops::Range<usize>, std::ops::Range<usize>)) -> Vec<u32> {
    let (cols, rows) = (cols.start.min(dw)..cols.end.min(dw), rows.start.min(dh)..rows.end.min(dh));
    let (pw, ph) = (cols.len(), rows.len());
    if sw == 0 || sh == 0 || pw == 0 || ph == 0 || src.len() < sw * sh { return vec![0; pw * ph]; }
    if (sw, sh) == (dw, dh) {
        return rows.flat_map(|y| src[y * sw..][cols.clone()].iter().copied()).collect();
    }
    let spans = |n: usize, s: usize, part: std::ops::Range<usize>| -> Vec<Vec<(usize, f32)>> {
        let step = s as f32 / n as f32;
        part.map(|i| {
            let (a, b) = (i as f32 * step, ((i + 1) as f32 * step).min(s as f32));
            let mut v = Vec::new();
            let mut k = a.floor() as usize;
            while (k as f32) < b && k < s {
                // Shares of the destination pixel, so a pixel's weights add
                // up to about 1 however large the enlargement (they were
                // source pixels' fractions, and below f32::EPSILON squared
                // past an enlargement of about 3000: nearly transparent).
                let w = (b.min(k as f32 + 1.0) - a.max(k as f32)) / step;
                if w > 0.0 { v.push((k, w)); }
                k += 1;
            }
            v
        }).collect()
    };
    let (xs, ys) = (spans(dw, sw, cols), spans(dh, sh, rows));
    let mut out = vec![0u32; pw * ph];
    for (dy, ys) in ys.iter().enumerate() {
        for (dx, xs) in xs.iter().enumerate() {
            // Premultiplied sums, so transparent pixels lend no colour.
            let (mut c, mut a, mut total) = ([0f32; 3], 0f32, 0f32);
            for &(sy, wy) in ys {
                for &(sx, wx) in xs {
                    let (p, w) = (src[sy * sw + sx], wx * wy);
                    let pa = (p >> 24) as f32 / 255.0;
                    for (k, sh) in [16u32, 8, 0].into_iter().enumerate() { c[k] += ((p >> sh) & 0xFF) as f32 * pa * w; }
                    a += pa * w;
                    total += w;
                }
            }
            if a <= 0.0 || total <= 0.0 { continue; }
            let ch = |k: usize| (c[k] / a).round().clamp(0.0, 255.0) as u32;
            let alpha = (a / total * 255.0).round().clamp(0.0, 255.0) as u32;
            out[dy * pw + dx] = alpha << 24 | ch(0) << 16 | ch(1) << 8 | ch(2);
        }
    }
    out
}

/// Whether a line's style mask `style` draws its `n`th step (from 0): one
/// bit a step, or, on a scratch surface at a display scale (`pel_space`),
/// one bit every `dp` host steps, as many as the pel it stands for.
fn style_on(pel_space: Option<(f64, i32, i32)>, style: u16, n: u32) -> bool {
    let k = match pel_space { Some((dp, _, _)) => (f64::from(n) / dp) as u32, None => n };
    style & (0x8000 >> (k % 16)) != 0
}

/// The pel an area pattern is looked up at for PM `(x, y)`: itself, or on
/// a scratch surface at a display scale the pel its host pixel lies in.
fn pel_of(pel_space: Option<(f64, i32, i32)>, x: i32, y: i32) -> (i32, i32) {
    match pel_space {
        Some((dp, ox, oy)) => ((f64::from(x + ox) / dp).floor() as i32, (f64::from(y + oy) / dp).floor() as i32),
        None => (x, y),
    }
}

/// A font's pixel size at `dp`, at least 1.
fn scaled_px(px: u16, dp: f64) -> u16 {
    (f64::from(px) * dp).round().clamp(1.0, f64::from(u16::MAX)) as u16
}

impl HiRes {
    /// Pel coordinate `i` (PM, either axis) as a host-pixel coordinate.
    fn g(&self, i: i32) -> i32 {
        (f64::from(i) * self.dp).round().clamp(-1e7, 1e7) as i32
    }

    /// A one-pel line's thickness in host pixels.
    fn thickness(&self) -> i32 {
        (self.dp.round() as i32).max(1)
    }

    /// A one-pel line's thickness in pel cell `i`: [`Self::thickness`],
    /// at most the cell's own host pixels, so a line stays inside the
    /// pels it changes (code review 2026-12-09: at 1.5 the cells are 2
    /// and 1 host pixels wide, and a line 2 wide spilled into the next
    /// cell, past the area synced and clipped).
    fn thickness_in(&self, i: i32) -> i32 {
        self.thickness().min(self.g(i.saturating_add(1)) - self.g(i)).max(1)
    }
}

/// A surface shared between the drawing API threads and the compositor.
pub type SharedSurface = Arc<Mutex<Surface>>;

impl Surface {
    /// A blank surface; each dimension is capped at [`MAX_SURFACE_DIM`].
    pub fn new(width: u32, height: u32) -> Self {
        let (width, height) = (width.min(MAX_SURFACE_DIM), height.min(MAX_SURFACE_DIM));
        let n = width as usize * height as usize;
        Surface {
            buffer: vec![SURFACE_BLANK; n], width, height, generation: 0, changed: Damage::new(width as i32, height as i32),
            hires: None,
            pel_space: None,
            #[cfg(test)]
            record: None,
            page: None,
        }
    }

    pub fn shared(width: u32, height: u32) -> SharedSurface {
        Arc::new(Mutex::new(Surface::new(width, height)))
    }

    /// Change the size, keeping the old content where it still fits.
    ///
    /// PM coordinates start at the bottom-left corner, so the content stays
    /// anchored there: the bottom rows are kept when the height changes, the
    /// left columns when the width changes. Areas the old surface did not
    /// cover are blank until the application repaints them; without this, an
    /// interactive resize would show a blank window until then.
    pub fn resize(&mut self, width: u32, height: u32) { self.resize_moved(width, height, 0, 0); }

    /// [`Self::resize`] with the old content `(dx, dy)` further right and up
    /// (PM coordinates): one that keeps to the top edge goes up with it.
    pub fn resize_moved(&mut self, width: u32, height: u32, dx: i32, dy: i32) {
        let (width, height) = (width.min(MAX_SURFACE_DIM), height.min(MAX_SURFACE_DIM));
        if (width, height) == (self.width, self.height) { return; }
        let mut next = vec![SURFACE_BLANK; width as usize * height as usize];
        let (ow, oh) = (self.width as i32, self.height as i32);
        // Old row r (from the top) holds PM y = oh-1-r; that y is new row
        // r + (height - oh).
        let shift = (height as i32 - oh).saturating_sub(dy);
        super::damage::blit_clipped(&mut next, width as usize, &self.buffer, ow.max(1) as usize,
                                    dx, shift, ow, oh, Rect::at(0, 0, width as i32, height as i32));
        self.buffer = next;
        self.width = width;
        self.height = height;
        self.generation += 1;
        self.changed = Damage::new(width as i32, height as i32);
        self.changed.add_all();
        if let Some(dp) = self.hires.as_ref().map(|h| h.dp) {
            self.hires = None;
            self.set_dp(dp as f32);
        }
    }

    /// Keep a copy in host pixels at `dp` (a window's surface, ADR-0159),
    /// or none at dp 1. The copy starts as the pels enlarged; a surface
    /// whose host size would pass [`MAX_SURFACE_DIM`] keeps none.
    pub fn set_dp(&mut self, dp: f32) {
        let dp = f64::from(dp);
        if (dp - 1.0).abs() < 1e-3 || !(1.0..=8.0).contains(&dp) {
            self.hires = None;
            return;
        }
        if self.hires.as_ref().is_some_and(|h| (h.dp - dp).abs() < 1e-6) { return; }
        let (hw, hh) = ((f64::from(self.width) * dp).round(), (f64::from(self.height) * dp).round());
        if hw > f64::from(MAX_SURFACE_DIM) || hh > f64::from(MAX_SURFACE_DIM) {
            self.hires = None;
            return;
        }
        let mut snapshot = self.buffer.clone();
        // Every pel differs from the snapshot once: the first sync enlarges all.
        for p in &mut snapshot { *p = !*p; }
        self.hires = Some(Box::new(HiRes { surface: Surface::new(hw as u32, hh as u32), dp, snapshot }));
        self.sync_hires(Rect::at(0, 0, self.width as i32, self.height as i32));
    }

    /// The scale of the host-pixel copy (1 without one).
    pub fn dp(&self) -> f32 {
        self.hires.as_ref().map_or(1.0, |h| h.dp as f32)
    }

    /// The copy in host pixels, brought up to date with pels written past
    /// the drawing operations; `None` at dp 1.
    pub fn hires(&mut self) -> Option<&Surface> {
        if self.hires.is_some() {
            self.sync_hires(Rect::at(0, 0, self.width as i32, self.height as i32));
        }
        self.hires.as_ref().map(|h| &h.surface)
    }

    /// The host-pixel rectangle (rows from the top) of the copy under the
    /// pel rectangle `r` (rows from the top); `r` itself at dp 1.
    pub fn hires_rect(&self, r: Rect) -> Rect {
        let Some(h) = self.hires.as_ref() else { return r };
        let r = r.intersect(&self.bounds());
        if r.is_empty() { return Rect::EMPTY; }
        let rows = self.host_rows(h, r.y0).start..self.host_rows(h, r.y1 - 1).end;
        let hw = h.surface.width as i32;
        Rect::new(h.g(r.x0).clamp(0, hw), rows.start, h.g(r.x1).clamp(0, hw), rows.end)
    }

    /// The host pixels under the `w` × `h` pels with lower-left corner
    /// `(x, y)` (PM), top row first, when the surface has a copy and the
    /// block lies on it: a blit's source at the scale (ADR-0159 addenda; at
    /// a fractional scale the block's host size follows its cells). `None`
    /// otherwise.
    pub fn host_block(&mut self, x: i64, y: i64, w: i64, h: i64) -> Option<Arc<HostImage>> {
        self.hires.as_ref()?;
        let (sw, sh) = (i64::from(self.width), i64::from(self.height));
        if w <= 0 || h <= 0 || x < 0 || y < 0 || x + w > sw || y + h > sh { return None; }
        let r = Rect::new(x as i32, (sh - y - h) as i32, (x + w) as i32, (sh - y) as i32);
        self.sync_hires(r);
        let hr = self.hires_rect(r);
        let hs = &self.hires.as_ref()?.surface;
        let (hw, bw) = (hs.width as usize, hr.width() as usize);
        let argb = (hr.y0..hr.y1).flat_map(|row| hs.buffer[row as usize * hw + hr.x0 as usize..][..bw].iter().copied()).collect();
        Some(Arc::new(HostImage { w: bw as u32, h: hr.height() as u32, argb }))
    }

    /// The host pixels of the source rectangle `(x, y, w, h)` (pels, PM)
    /// for a blit onto the target rectangle `onto`: those of the part on
    /// the surface, when it has a copy.
    pub fn host_source(&mut self, (x, y, w, h): (i64, i64, i64, i64), onto: (i64, i64, i64, i64)) -> Option<HostSource> {
        let dp = self.hires.as_ref()?.dp;
        let (x1, y1) = (x.checked_add(w)?, y.checked_add(h)?);
        let (cx, cy) = (x.max(0), y.max(0));
        let g = |v: i64| (v as f64 * dp).round() as i64;
        let whole = (g(x1).checked_sub(g(x))?, g(y1).checked_sub(g(y))?);
        if whole.0.max(whole.1) > MAX_HOST_SOURCE { return None; }
        let image = self.host_block(cx, cy, x1.min(self.width.into()) - cx, y1.min(self.height.into()) - cy)?;
        Some(HostSource {
            image, left: g(cx) - g(x), bottom: g(cy) - g(y), whole,
            x: onto.0.try_into().ok()?, y: onto.1.try_into().ok()?, w: onto.2.try_into().ok()?, h: onto.3.try_into().ok()?,
        })
    }

    /// Host-pixel rows (from the top) of pel row `sy` (from the top).
    fn host_rows(&self, h: &HiRes, sy: i32) -> std::ops::Range<i32> {
        let (ph, hh) = (self.height as i32, h.surface.height as i32);
        (hh - h.g(ph - sy)).max(0)..(hh - h.g(ph - 1 - sy)).min(hh)
    }

    /// Enlarge into the copy every pel of `r` (screen rows) that differs
    /// from the snapshot, and take it into the snapshot.
    fn sync_hires(&mut self, r: Rect) { self.enlarge(r, false); }

    /// [`Self::sync_hires`], or all of `r`.
    fn enlarge(&mut self, r: Rect, is_all: bool) {
        let Some(mut h) = self.hires.take() else { return };
        let r = r.intersect(&self.bounds());
        let (w, hw) = (self.width as usize, h.surface.width as usize);
        for sy in r.y0..r.y1 {
            let rows = self.host_rows(&h, sy);
            for x in r.x0..r.x1 {
                let i = sy as usize * w + x as usize;
                let p = self.buffer[i];
                if !is_all && h.snapshot[i] == p { continue; }
                h.snapshot[i] = p;
                let (c0, c1) = (h.g(x).max(0) as usize, (h.g(x + 1) as usize).min(hw));
                for hy in rows.clone() {
                    h.surface.buffer[hy as usize * hw..][c0..c1].fill(p);
                }
            }
        }
        self.hires = Some(h);
    }

    /// Take `r` (screen rows) of the pels into the snapshot as they are:
    /// the copy was drawn there at the scale.
    fn snap_hires(&mut self, r: Rect) {
        let Some(h) = self.hires.as_mut() else { return };
        let r = r.intersect(&Rect::at(0, 0, self.width as i32, self.height as i32));
        let w = self.width as usize;
        for sy in r.y0..r.y1 {
            let a = sy as usize * w;
            h.snapshot[a + r.x0 as usize..a + r.x1 as usize].copy_from_slice(&self.buffer[a + r.x0 as usize..a + r.x1 as usize]);
        }
    }

    /// `op` drawn again in host pixels, or `None` when it is enlarged from
    /// the pels it changes instead.
    fn scaled_ops(h: &HiRes, op: &DrawOp) -> Option<Vec<DrawOp>> {
        let cell = |lo: i32, hi: i32| (h.g(lo), h.g(hi.saturating_add(1)) - 1);
        Some(match *op {
            DrawOp::Clear => vec![DrawOp::Clear],
            DrawOp::Pel { x, y, color, mix } => {
                let ((x1, x2), (y1, y2)) = (cell(x, x), cell(y, y));
                vec![DrawOp::Box { x1, y1, x2, y2, color, fill: true, mix }]
            }
            DrawOp::Box { x1, y1, x2, y2, color, fill, mix } => {
                let ((l, r), (b, tp)) = (cell(x1.min(x2), x1.max(x2)), cell(y1.min(y2), y1.max(y2)));
                if fill {
                    vec![DrawOp::Box { x1: l, y1: b, x2: r, y2: tp, color, fill: true, mix }]
                } else {
                    // The outline's sides at the start of their cells.
                    let (xl, xr, yb, yt) = (h.g(x1.min(x2)), h.g(x1.max(x2)), h.g(y1.min(y2)), h.g(y1.max(y2)));
                    let side = |x1, y1, x2, y2| DrawOp::Box { x1, y1, x2, y2, color, fill: true, mix };
                    if mix != Mix::Overpaint && mix != Mix::LeaveAlone { return None; }
                    let (tb, tt) = (h.thickness_in(y1.min(y2)), h.thickness_in(y1.max(y2)));
                    let (tl, tr) = (h.thickness_in(x1.min(x2)), h.thickness_in(x1.max(x2)));
                    vec![side(l, yb, r, yb + tb - 1), side(l, yt, r, yt + tt - 1),
                         side(xl, b, xl + tl - 1, tp), side(xr, b, xr + tr - 1, tp)]
                }
            }
            DrawOp::Line { x1, y1, x2, y2, color, mix, style } if style == 0xFFFF && (x1 == x2 || y1 == y2) => {
                let ((l, r), (b, tp)) = if y1 == y2 {
                    (cell(x1.min(x2), x1.max(x2)), (h.g(y1), h.g(y1) + h.thickness_in(y1) - 1))
                } else {
                    ((h.g(x1), h.g(x1) + h.thickness_in(x1) - 1), cell(y1.min(y2), y1.max(y2)))
                };
                vec![DrawOp::Box { x1: l, y1: b, x2: r, y2: tp, color, fill: true, mix }]
            }
            // A solid diagonal line: the same line between the cells' corners,
            // drawn with a brush `round(dp)` wide (HiDPI, ADR-0159), no
            // wider than the last cells, so it ends inside them.
            DrawOp::Line { x1, y1, x2, y2, color, mix, style }
                if style == SOLID_LINE && matches!(mix, Mix::Overpaint | Mix::LeaveAlone) => {
                let (tx, ty) = (h.thickness_in(x1.max(x2)), h.thickness_in(y1.max(y2)));
                let (x1, y1, x2, y2) = (h.g(x1), h.g(y1), h.g(x2), h.g(y2));
                (0..tx).flat_map(|dx| (0..ty).map(move |dy| DrawOp::Line {
                    x1: x1 + dx, y1: y1 + dy, x2: x2 + dx, y2: y2 + dy, color, mix, style }))
                    .collect()
            }
            // The controls' anti-aliased shapes at the scale (never a
            // program's drawing, which programs could read back).
            DrawOp::Smooth { ref shape, color } => {
                let k = h.dp as f32;
                vec![DrawOp::Smooth { shape: shape.mapped(|x, y| (x * k, y * k), k), color }]
            }
            DrawOp::Text { x, y, ref text, color, cjk } => {
                let spec = FontSpec { cjk, ..FontSpec::system() };
                let descent = font::metrics(spec).descent;
                let font = FontSpec { px: scaled_px(spec.px, h.dp), ..spec };
                vec![DrawOp::TextFont { x: h.g(x), y: h.g(y.saturating_add(descent)), text: text.clone(), color, font, mix: Mix::Overpaint }]
            }
            DrawOp::TextFont { x, y, ref text, color, font, mix } => {
                let font = FontSpec { px: scaled_px(font.px, h.dp), ..font };
                vec![DrawOp::TextFont { x: h.g(x), y: h.g(y), text: text.clone(), color, font, mix }]
            }
            // Rotated and sheared text too: the matrix is linear, so the
            // glyphs at the scaled size under it are the pels' glyphs times
            // dp (ADR-0159 addendum).
            DrawOp::GlyphRun { ref glyphs, color, font, mix, matrix } => {
                let font = FontSpec { px: scaled_px(font.px, h.dp), ..font };
                let glyphs = glyphs.iter().map(|&(c, x, y)| (c, h.g(x), h.g(y))).collect();
                vec![DrawOp::GlyphRun { glyphs, color, font, mix, matrix }]
            }
            // A picture with a larger version: that one, resampled to the
            // cells (HiDPI step 5).
            DrawOp::BlitAlpha { x, y, w, h: ph, hi: Some(ref img), .. } => {
                let (hx, hy) = (h.g(x), h.g(y));
                let (hw, hh) = (h.g(x.saturating_add(w as i32)) - hx, h.g(y.saturating_add(ph as i32)) - hy);
                if hw <= 0 || hh <= 0 { return None; }
                // Only the part on the copy (PM rows, from the bottom).
                let (sw, sh) = (h.surface.width as i32, h.surface.height as i32);
                let (vx0, vx1) = (hx.max(0), hx.saturating_add(hw).min(sw));
                let (vy0, vy1) = (hy.max(0), hy.saturating_add(hh).min(sh));
                if vx0 >= vx1 || vy0 >= vy1 { return Some(Vec::new()); }
                let top = hy + hh;
                let part = ((vx0 - hx) as usize..(vx1 - hx) as usize, (top - vy1) as usize..(top - vy0) as usize);
                let top_first = resample_argb_part(&img.argb, (img.w as usize, img.h as usize), (hw as usize, hh as usize), part);
                let vw = (vx1 - vx0) as usize;
                let argb = top_first.chunks(vw).rev().flatten().copied().collect();
                vec![DrawOp::BlitAlpha { x: vx0, y: vy0, w: vw as u32, h: (vy1 - vy0) as u32, argb, hi: None }]
            }
            _ => return None,
        })
    }

    /// A raster-operation blit drawn again in host pixels (ADR-0159
    /// addendum): each host pixel of a pel's cell becomes [`rop3`]`(rop, P,
    /// S, D)` with P the pattern's colour at the pel, S the source (its host
    /// pixel when the blit carries the source's host copy, else its pel)
    /// and D the host pixel itself. An operation that reads the
    /// destination (`DSTINVERT`, a mask's AND or OR, XOR) keeps the detail
    /// drawn at the scale under it, and one drawn twice that undoes itself
    /// puts the copy back; one that reads only P and S gives the source's
    /// host pixels, or its pel across the cell as enlarging it would. False
    /// for any other operation.
    fn blit_at_scale(h: &mut HiRes, op: &DrawOp) -> bool {
        let DrawOp::Blit { x, y, w, h: bh, ref src, rop, pattern, ref hi_src } = *op else { return false };
        if src.as_ref().is_some_and(|v| v.len() != w as usize * bh as usize) { return true; }
        // The source's host pixels, mapped onto the host pixels of the
        // target rectangle they span (i64: its corners come from the guest).
        let hi_src = hi_src.as_ref().and_then(|s| {
            let img = &*s.image;
            let ok = img.w > 0 && img.h > 0 && img.argb.len() == img.w as usize * img.h as usize
                && (1..=MAX_HOST_SOURCE).contains(&s.whole.0) && (1..=MAX_HOST_SOURCE).contains(&s.whole.1);
            let g = |v: i64| (v as f64 * h.dp).round() as i64;
            let (tx, ty) = (g(i64::from(s.x)), g(i64::from(s.y)));
            let (tw, th) = (g(i64::from(s.x) + i64::from(s.w)) - tx, g(i64::from(s.y) + i64::from(s.h)) - ty);
            (ok && tw > 0 && th > 0).then_some((s, tx, ty, tw, th))
        });
        let (hw, hh) = (h.surface.width as i64, h.surface.height as i64);
        // The pels whose cells lie on the copy (i64: x, y, w, h come from
        // the guest).
        let (pw, ph) = ((hw as f64 / h.dp).ceil() as i64, (hh as f64 / h.dp).ceil() as i64);
        let cols = (-(x as i64)).max(0)..(w as i64).min(pw - x as i64);
        let rows = (-(y as i64)).max(0)..(bh as i64).min(ph - y as i64);
        for r in rows {
            for c in cols.clone() {
                let s = match src {
                    Some(v) => match v[r as usize * w as usize + c as usize] {
                        Some(s) => s,
                        None => continue,
                    },
                    None => 0,
                };
                let (px, py) = ((x as i64 + c) as i32, (y as i64 + r) as i32);
                let p = pattern.color_at(px, py);
                let (hx0, hx1) = (h.g(px).max(0), h.g(px + 1).min(hw as i32));
                let (hy0, hy1) = (h.g(py).max(0), h.g(py + 1).min(hh as i32));
                for hy in hy0..hy1 {
                    let row = (hh as i32 - 1 - hy) as usize * hw as usize;
                    for hx in hx0..hx1 {
                        let s = match hi_src {
                            Some((from, tx, ty, tw, th)) => {
                                let (iw, ih) = (i64::from(from.image.w), i64::from(from.image.h));
                                let sx = (((i64::from(hx) - tx) * from.whole.0).div_euclid(tw) - from.left).clamp(0, iw - 1);
                                let sy = (((i64::from(hy) - ty) * from.whole.1).div_euclid(th) - from.bottom).clamp(0, ih - 1);
                                from.image.argb[((ih - 1 - sy) * iw + sx) as usize]
                            }
                            None => s,
                        };
                        let d = &mut h.surface.buffer[row + hx as usize];
                        *d = rop3(rop, p, s, *d);
                    }
                }
            }
        }
        true
    }

    /// `op`, a [`DrawOp::Shape`], [`DrawOp::Figures`] (or [`DrawOp::Fine`])
    /// with an overpaint or leave-alone outline and an overpaint fill, or a
    /// patterned [`DrawOp::Line`], drawn again into the copy at the scale
    /// (HiDPI, ADR-0159 addenda; patterns and line styles in pels, each bit
    /// `dp` host pixels, `pel_space`): its points mapped into their
    /// cells (cell centres where the inside is by pel centres, the cells'
    /// corners where it is by the top-left rule), its outline and boundary
    /// `round(width · dp)` wide. Drawn in a scratch surface of the touched
    /// cells, `clip` (host rows from the top), so nothing lands past them.
    /// False (then the pels are enlarged) for any other operation.
    fn figures_at_scale(h: &mut HiRes, op: &DrawOp, clip: Rect) -> bool {
        /// What `figures` is given for `op`; `centres`: the inside by pel
        /// centres (else the top-left rule).
        struct Parts<'a> {
            figures: Vec<(&'a [(i32, i32)], bool)>,
            rule: Option<FillRule>,
            centres: bool,
            boundary: u32,
            fill: Option<AreaFill>,
            stroke: Option<Stroke>,
        }
        // An arc's exact points, used in place of its pels (ADR-0159 addendum).
        let (op, exact) = match op {
            DrawOp::Fine { shape, points } => (shape.as_ref(), Some(points)),
            other => (other, None),
        };
        // A line `scaled_ops` left (a patterned one, or a diagonal with
        // another mix than overpaint): an open path of its two ends. A box
        // outline with another mix: its closed path (each pel of a box's
        // outline once, as `apply` draws it; `scaled_ops`' four sides would
        // overlap at the corners, and XOR them twice).
        let line_ends;
        let box_corners;
        let Parts { figures, rule, centres, boundary, fill, stroke } = match op {
            DrawOp::Line { x1, y1, x2, y2, color, mix, style } => {
                line_ends = [(*x1, *y1), (*x2, *y2)];
                Parts { figures: vec![(line_ends.as_slice(), false)], rule: None, centres: true, boundary: 0, fill: None,
                        stroke: Some(Stroke { color: *color, mix: *mix, style: *style, width: 1 }) }
            }
            DrawOp::Box { x1, y1, x2, y2, color, fill: false, mix } => {
                box_corners = [(*x1, *y1), (*x2, *y1), (*x2, *y2), (*x1, *y2)];
                Parts { figures: vec![(box_corners.as_slice(), true)], rule: None, centres: true, boundary: 0, fill: None,
                        stroke: Some(Stroke { color: *color, mix: *mix, style: SOLID_LINE, width: 1 }) }
            }
            DrawOp::Shape { points, closed, fill, stroke } => Parts {
                figures: vec![(points.as_slice(), *closed)], rule: closed.then_some(FillRule::Alternate), centres: true,
                boundary: Self::shape_boundary(*fill, *stroke), fill: *fill, stroke: *stroke,
            },
            DrawOp::Figures { figures, rule, boundary, fill, stroke } => Parts {
                figures: Self::figure_slices(figures), rule: *rule, centres: *boundary != 0,
                boundary: *boundary, fill: *fill, stroke: *stroke,
            },
            _ => return false,
        };
        // Every mix: each one is a function of a pixel and the colour drawn,
        // and the mask below paints each pixel once, so XOR drawn twice puts
        // the copy back as it puts the pels back (ADR-0159 addendum).
        // Patterns and line styles keep their pel spacing (`pel_space`).
        if clip.is_empty() { return false; }
        let wide = |w: u32| (f64::from(w.max(1)) * h.dp).round() as u32;
        let stroke = stroke.map(|s| Stroke { width: wide(s.width), ..s });
        let boundary = if boundary == 0 { 0 } else { wide(boundary) };
        if stroke.is_some_and(|s| s.width > MAX_STROKE_WIDTH) || boundary > MAX_BOUNDARY_WIDTH { return false; }
        // Host PM coordinates of the scratch surface: x from the clip's
        // left, y from its bottom row.
        let hh = h.surface.height as i32;
        let (ox, oy) = (clip.x0, hh - clip.y1);
        // The cell's centre, rounded down: a brush `w` wide around it then
        // covers the cell at a whole scale (`round` put an even one a pixel
        // into the next cell).
        let centre = |v: i32| ((f64::from(v) + 0.5) * h.dp - 0.5).floor().clamp(-1e7, 1e7) as i32;
        // By the top-left rule a pel area keeps the columns x1..x2 but the
        // first and the rows above y1 up to y2 (PM rows; the screen's bottom
        // edge is left out): their cells are g(x1)..g(x2) and g(y1 + 1)..
        // g(y2 + 1), which the same rule keeps of these corners.
        let map = |(x, y): (i32, i32)| if centres {
            (centre(x), centre(y))
        } else {
            (h.g(x), h.g(y.saturating_add(1)) - 1)
        };
        let mut mapped: Vec<(Vec<(i32, i32)>, bool)> = figures.iter()
            .map(|(pts, closed)| (pts.iter().map(|&p| { let (x, y) = map(p); (x - ox, y - oy) }).collect(), *closed))
            .collect();
        // The exact points, each figure's: mapped as a pel's are (`centre`
        // or the top-left rule's corners above), without rounding to a pel
        // first.
        if let Some(exact) = exact && exact.len() == mapped.len() {
            let clamp = |v: f64| v.clamp(-1e7, 1e7);
            let at = |(x, y): (f32, f32)| -> (i32, i32) {
                let (x, y) = (f64::from(x), f64::from(y));
                if centres {
                    (clamp(((x + 0.5) * h.dp - 0.5).floor()) as i32, clamp(((y + 0.5) * h.dp - 0.5).floor()) as i32)
                } else {
                    (clamp((x * h.dp).round()) as i32, clamp(((y + 1.0) * h.dp).round()) as i32 - 1)
                }
            };
            let mut left = MAX_FIGURE_POINTS;
            for ((pts, _), e) in mapped.iter_mut().zip(exact) {
                let take = e.len().min(left);
                left -= take;
                *pts = e[..take].iter().map(|&p| { let (x, y) = at(p); (x - ox, y - oy) }).collect();
            }
        }
        let (cw, ch, hw) = (clip.width() as usize, clip.height() as usize, h.surface.width as usize);
        let mut scratch = Surface::new(cw as u32, ch as u32);
        scratch.pel_space = Some((h.dp, ox, oy));
        for r in 0..ch {
            let at = (clip.y0 as usize + r) * hw + clip.x0 as usize;
            scratch.buffer[r * cw..(r + 1) * cw].copy_from_slice(&h.surface.buffer[at..at + cw]);
        }
        let edges = if centres { region::Edges::Centres } else { region::Edges::TopLeft };
        match (op, mapped.as_slice()) {
            // A styled line: `round(dp)` one-pixel lines side by side across
            // its minor axis, so its dashes keep their length (a square brush
            // lengthened each by a pixel).
            (DrawOp::Line { color, mix, style, .. }, [(ends, _)]) if ends.len() == 2 => {
                let ((x1, y1), (x2, y2)) = (ends[0], ends[1]);
                let across_y = (x2 - x1).abs() >= (y2 - y1).abs();
                for k in 0..h.thickness() {
                    let (dx, dy) = if across_y { (0, k) } else { (k, 0) };
                    scratch.apply(&DrawOp::Line { x1: x1 + dx, y1: y1 + dy, x2: x2 + dx, y2: y2 + dy,
                                                  color: *color, mix: *mix, style: *style });
                }
            }
            _ => scratch.figures(&Self::figure_slices(&mapped), rule, edges, boundary, fill, stroke),
        }
        for r in 0..ch {
            let at = (clip.y0 as usize + r) * hw + clip.x0 as usize;
            h.surface.buffer[at..at + cw].copy_from_slice(&scratch.buffer[r * cw..(r + 1) * cw]);
        }
        true
    }

    /// The areas changed since the last call (screen coordinates, inside
    /// the surface, apart from one another), and start anew. A compositor
    /// that keeps a copy of the surface (the layered compositor's frame
    /// textures, the desktop server's pixmaps) refreshes only these parts;
    /// there is one such consumer at a time.
    pub fn take_changes(&mut self) -> Vec<Rect> {
        self.changed.take()
    }

    /// Pels written past the drawing operations.
    fn note_pels(&mut self, r: Rect) {
        self.tell_page(|page, surface| page.note_pels(r, surface));
        self.note_change(r);
    }

    fn note_change(&mut self, r: Rect) {
        self.changed.add(r);
    }

    /// Screen rows a string with its baseline on PM row `y` may touch, as a
    /// full-width band: one line height below the baseline and two above it
    /// (accents and fallback glyphs can be taller than the face's ascent).
    fn text_rows(&self, y: i32, spec: FontSpec) -> Rect {
        let y = y.clamp(-TEXT_COORD_LIMIT, TEXT_COORD_LIMIT);
        let baseline = self.height as i32 - y;
        let lh = font::metrics(spec).line_height.max(1);
        Rect::new(0, baseline - 2 * lh, self.width as i32, baseline + lh)
    }

    /// A rectangle (screen coordinates, not yet clipped) that contains every
    /// pel `op` can change.
    fn op_bounds(&self, op: &DrawOp) -> Rect {
        match *op {
            // The shape in pels; its exact points lie within half a pel of
            // them, inside the brush's reach the shape's bounds include.
            DrawOp::Fine { ref shape, .. } => self.op_bounds(shape),
            DrawOp::Box { x1, y1, x2, y2, .. } => {
                let (x1, y1, x2, y2) = (self.clamp(x1), self.clamp(y1), self.clamp(x2), self.clamp(y2));
                Rect::new(x1.min(x2), self.row(y1.max(y2)), x1.max(x2) + 1, self.row(y1.min(y2)) + 1)
            }
            DrawOp::Line { x1, y1, x2, y2, .. } => match self.clip_line(x1, y1, x2, y2) {
                Some((x1, y1, x2, y2)) =>
                    Rect::new(x1.min(x2), self.row(y1.max(y2)), x1.max(x2) + 1, self.row(y1.min(y2)) + 1),
                None => Rect::EMPTY,
            },
            DrawOp::Text { y, cjk, .. } => {
                let spec = FontSpec { cjk, ..FontSpec::system() };
                self.text_rows(y.saturating_add(font::metrics(spec).descent), spec)
            }
            DrawOp::TextFont { y, font, .. } => self.text_rows(y, font),
            DrawOp::GlyphRun { ref glyphs, font, matrix, .. } => self.glyph_run_area(glyphs, font, matrix),
            DrawOp::Pel { x, y, .. } => match self.index(x, y) {
                Some(_) => Rect::at(x, self.row(y), 1, 1),
                None => Rect::EMPTY,
            },
            DrawOp::Blit { x, y, w, h, .. } | DrawOp::BlitAlpha { x, y, w, h, .. } | DrawOp::Pels { x, y, w, h, .. } => {
                // i64: the guest supplies all four; clamp to just outside.
                let lim = |v: i64| v.clamp(-1, MAX_SURFACE_DIM as i64 + 1) as i32;
                let (x, y, w, h) = (x as i64, y as i64, w as i64, h as i64);
                let height = self.height as i64;
                Rect::new(lim(x), lim(height - (y + h)), lim(x + w), lim(height - y))
            }
            DrawOp::Shape { ref points, stroke, fill, closed } =>
                self.shape_area(&[(points, closed)], stroke, Self::shape_boundary(fill, stroke)),
            DrawOp::Figures { ref figures, boundary, stroke, .. } =>
                self.shape_area(&Self::figure_slices(figures), stroke, boundary),
            DrawOp::Clear => self.bounds(),
            DrawOp::Smooth { ref shape, .. } => {
                let (x0, y0, x1, y1) = shape.pel_box();
                let (x0, x1, y0, y1) = (self.clamp(x0), self.clamp(x1), self.clamp(y0), self.clamp(y1));
                Rect::new(x0, self.row(y1), x1 + 1, self.row(y0) + 1)
            }
        }
    }

    /// The change counter (see the field); differs whenever the pixels or
    /// the size may have changed since it was last read.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Screen row (top-first) of PM row `y`.
    fn row(&self, y: i32) -> i32 {
        self.height as i32 - 1 - y
    }

    pub fn bounds(&self) -> Rect {
        Rect::at(0, 0, self.width as i32, self.height as i32)
    }

    /// Apply `mix` with colour `color` to every pel of `r` (screen
    /// coordinates), clipped to the surface.
    fn mix_rect(&mut self, r: Rect, color: u32, mix: Mix) {
        let r = r.intersect(&self.bounds());
        if r.is_empty() { return; }
        if mix == Mix::Overpaint {
            fill_clipped(&mut self.buffer, self.width as usize, r, r, color & RGB_MASK);
            return;
        }
        let w = self.width as usize;
        for y in r.y0..r.y1 {
            let row = &mut self.buffer[y as usize * w..][r.x0 as usize..r.x1 as usize];
            for p in row {
                *p = mix.apply(color, *p);
            }
        }
    }

    /// Apply `mix` to the pel at PM `(x, y)`; outside the surface does nothing.
    fn mix_pel(&mut self, x: i32, y: i32, color: u32, mix: Mix) {
        if let Some(i) = self.index(x, y) {
            self.buffer[i] = mix.apply(color, self.buffer[i]);
        }
    }

    fn index(&self, x: i32, y: i32) -> Option<usize> {
        (x >= 0 && y >= 0 && (x as u32) < self.width && (y as u32) < self.height)
            .then(|| self.row(y) as usize * self.width as usize + x as usize)
    }

    /// Clamp a PM coordinate to just outside the surface on either side.
    /// Nothing visible changes (a clamped edge stays off the surface), and
    /// arithmetic on the result cannot overflow.
    fn clamp(&self, v: i32) -> i32 {
        v.clamp(-1, self.width.max(self.height) as i32 + 1)
    }

    /// Clip the line `(x1, y1)`–`(x2, y2)` to one pel outside the surface
    /// (Liang–Barsky), so drawing it costs at most the surface's size even
    /// for guest coordinates near the `i32` limits. Lines with both ends in
    /// that area are returned unchanged and drawn pel-exact; `None` when the
    /// line misses it.
    fn clip_line(&self, x1: i32, y1: i32, x2: i32, y2: i32) -> Option<(i32, i32, i32, i32)> {
        self.clip_line_margin(x1, y1, x2, y2, 0)
    }

    /// Overwrite PM row `y` from column 0 with `pels` (clipped).
    pub fn put_row(&mut self, y: i32, pels: &[u32]) {
        if let Some(i) = self.index(0, y) {
            self.generation += 1;
            self.note_pels(Rect::at(0, self.row(y), self.width as i32, 1));
            let n = pels.len().min(self.width as usize);
            for (d, &p) in self.buffer[i..i + n].iter_mut().zip(pels) {
                *d = p & RGB_MASK;
            }
        }
    }

    /// Overwrite PM row `y` from column `x` with `pels`, clipped to the
    /// surface (the VIO window writes its text screen this way).
    /// Pels `r` (screen coordinates, top row first) as drawn at the scale
    /// elsewhere: `pixels` (rows `pw` long) into the copy in host pixels
    /// over `r`'s cells, as many as both hold, and `r`'s pels taken as they
    /// are, so they are not enlarged over it. A surface without a copy
    /// ignores it. The VIO window's text (ADR-0159 step 2b part 4).
    pub fn put_hires(&mut self, r: Rect, pixels: &[u32], pw: usize) {
        if self.hires.is_none() { return; }
        // Pels changed elsewhere first, then this.
        self.sync_hires(r);
        let hr = self.hires_rect(r);
        let Some(h) = self.hires.as_mut() else { return };
        let hw = h.surface.width as usize;
        let ph = pixels.len() / pw.max(1);
        let (w, rows) = (hr.width().max(0) as usize, hr.height().max(0) as usize);
        let (w, rows) = (w.min(pw), rows.min(ph));
        for y in 0..rows {
            let to = (hr.y0 as usize + y) * hw + hr.x0 as usize;
            h.surface.buffer[to..to + w].copy_from_slice(&pixels[y * pw..y * pw + w]);
        }
        self.snap_hires(r);
        self.generation += 1;
        self.note_pels(r.intersect(&self.bounds()));
    }

    pub fn put_span(&mut self, x: i32, y: i32, pels: &[u32]) {
        if y < 0 || y >= self.height as i32 || x >= self.width as i32 { return; }
        let skip = (-x).max(0) as usize;
        if skip >= pels.len() { return; }
        let x0 = x.max(0);
        let n = (pels.len() - skip).min((self.width as i32 - x0) as usize);
        let Some(i) = self.index(x0, y) else { return };
        self.generation += 1;
        self.note_pels(Rect::at(x0, self.row(y), n as i32, 1));
        for (d, &p) in self.buffer[i..i + n].iter_mut().zip(&pels[skip..]) {
            *d = p & RGB_MASK;
        }
    }

    /// `WinScrollWindow`: fill the PM rectangle `x0..x1` × `y0..y1`
    /// (exclusive at the right and top, clipped to the surface) with the
    /// pels `dx` to the left and `dy` below each of them, as they were
    /// before the call; a pel whose source is off the surface stays.
    pub fn scroll(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, dx: i32, dy: i32) {
        let (w, h) = (self.width as i32, self.height as i32);
        let (x0, y0, x1, y1) = (x0.max(0), y0.max(0), x1.min(w), y1.min(h));
        if x0 >= x1 || y0 >= y1 { return; }
        // The copy up to date where it moves from and to (pels written
        // past the operations there; code review 2026-12-09): a pel whose
        // source is off the surface stays, and its cell with it.
        if self.hires.is_some() {
            let (sx0, sy0) = (x0.saturating_sub(dx), y0.saturating_sub(dy));
            let (sx1, sy1) = (x1.saturating_sub(dx), y1.saturating_sub(dy));
            self.sync_hires(Rect::new(sx0, h.saturating_sub(sy1), sx1, h.saturating_sub(sy0)));
            self.sync_hires(Rect::new(x0, h - y1, x1, h - y0));
        }
        // The sources, read before anything is written (the areas overlap).
        let src: Vec<Vec<Option<u32>>> = (y0..y1).map(|y| {
            (x0..x1).map(|x| self.pel(x.saturating_sub(dx), y.saturating_sub(dy))).collect()
        }).collect();
        for (y, row) in (y0..y1).zip(src) {
            for (x, p) in (x0..x1).zip(row) {
                if let (Some(p), Some(i)) = (p, self.index(x, y)) {
                    self.buffer[i] = p;
                }
            }
        }
        self.generation += 1;
        let moved = Rect::new(x0, self.row(y1 - 1), x1, self.row(y0) + 1);
        self.note_pels(moved);
        // The copy in host pixels: moved as well at a whole scale, so what
        // was drawn crisp stays so; at a fractional one the cells do not
        // move by whole host pixels, and the moved pels are enlarged.
        if let Some(mut h) = self.hires.take() {
            let k = h.dp.round();
            if (h.dp - k).abs() < 1e-6 {
                let k = k as i32;
                h.surface.scroll(h.g(x0), h.g(y0), h.g(x1), h.g(y1), dx.saturating_mul(k), dy.saturating_mul(k));
                self.hires = Some(h);
                self.snap_hires(moved);
            } else {
                self.hires = Some(h);
                self.sync_hires(moved);
            }
        }
    }

    /// PM row `y` (`width` pels); `None` outside the surface.
    pub fn row_pels(&self, y: i32) -> Option<Vec<u32>> {
        let i = self.index(0, y)?;
        Some(self.buffer[i..i + self.width as usize].iter().map(|p| p & RGB_MASK).collect())
    }

    /// The pel at PM `(x, y)` as 0x00RRGGBB; `None` outside the surface.
    pub fn pel(&self, x: i32, y: i32) -> Option<u32> {
        self.index(x, y).map(|i| self.buffer[i] & RGB_MASK)
    }

    /// Apply `op`.
    pub fn draw(&mut self, op: DrawOp) {
        let touched = self.op_bounds(&op);
        self.tell_page(|page, surface| page.note(&op, touched, surface));
        // Pels written past the operations (`put_span`, `put_pixels` …)
        // into the copy first: what the operation leaves of them must not
        // be taken into the snapshot unenlarged (code review 2026-12-09).
        self.sync_hires(touched);
        self.apply(&op);
        // The copy in host pixels: drawn again at the scale, or the pels
        // the operation changed enlarged.
        let host_touched = self.hires_rect(touched);
        if let Some(mut h) = self.hires.take() {
            let scaled = match Self::scaled_ops(&h, &op) {
                Some(ops) => { for o in &ops { h.surface.apply(o); } true }
                None => Self::blit_at_scale(&mut h, &op) || Self::figures_at_scale(&mut h, &op, host_touched),
            };
            self.hires = Some(h);
            if scaled {
                self.snap_hires(touched);
            } else {
                // (A picture covers what was drawn at the scale, also where
                // the pels are the same.)
                self.enlarge(touched, matches!(op, DrawOp::Pels { .. }));
            }
        }
        self.note_change(touched);
        self.generation += 1;
        #[cfg(test)]
        if let Some(rec) = &mut self.record {
            rec.push(op);
        }
    }

    /// Keep what is drawn from here on as a printer page's items too.
    pub fn record_page(&mut self) {
        self.page = Some(Box::default());
    }

    fn tell_page(&mut self, tell: impl FnOnce(&mut PageRecord, &Surface)) {
        if let Some(mut page) = self.page.take() {
            tell(&mut page, self);
            self.page = Some(page);
        }
    }

    /// The bytes a printer page's items take, the last pels among them; 0
    /// for any other surface.
    pub fn page_bytes(&mut self) -> usize {
        self.tell_page(PageRecord::settle);
        self.page.as_ref().map_or(0, |p| p.bytes())
    }

    /// Make a printer page's items one picture of it.
    pub fn flatten_page(&mut self) { self.tell_page(PageRecord::flatten); }

    /// A printer page's items so far; it starts again with none.
    pub fn take_page(&mut self) -> Vec<PageItem> {
        self.tell_page(PageRecord::settle);
        self.page.as_mut().map_or_else(Vec::new, |p| std::mem::take(&mut **p).into_items())
    }

    /// Apply `op`, keeping only the pels inside `clip` (PM coordinates of
    /// the surface; `None` = unclipped, as fast as [`Surface::draw`]).
    ///
    /// Every operation is clipped the same way: the area it can touch
    /// (`op_bounds`) is saved, the operation applied, and the pels outside
    /// the clip region put back. So mixes, patterns, text and blits clip
    /// pel-exactly without each primitive knowing about regions. When the
    /// clip holds the whole area the operation is applied as is; when it
    /// misses it, nothing is drawn.
    pub fn draw_clipped(&mut self, op: DrawOp, clip: Option<&Region>) {
        let Some(clip) = clip else { return self.draw(op) };
        let touched = self.op_bounds(&op).intersect(&self.bounds());
        if touched.is_empty() { return self.draw(op); }
        // The touched area in PM coordinates (exclusive at the right / top).
        let pm = region::RRect::new(touched.x0, self.height as i32 - touched.y1,
                                    touched.x1, self.height as i32 - touched.y0);
        match clip.overlap(pm) {
            region::Overlap::Inside => return self.draw(op),
            region::Overlap::Outside => return,
            region::Overlap::Partial => {}
        }
        if let Some(page) = &mut self.page { page.set_clip(Some(clip)); }
        // The copy up to date before its block is saved (as in `draw`).
        self.sync_hires(touched);
        let (w, tw) = (self.width as usize, touched.width() as usize);
        let saved: Vec<u32> = (touched.y0..touched.y1)
            .flat_map(|sy| self.buffer[sy as usize * w + touched.x0 as usize..][..tw].iter().copied())
            .collect();
        // The copy in host pixels is clipped the same way, cell by cell:
        // its block under the touched pels, saved.
        let host_saved = self.hires.as_ref().map(|h| {
            let (hw, hh) = (h.surface.width as i32, h.surface.height as i32);
            let rows = self.host_rows(h, touched.y0).start..self.host_rows(h, touched.y1 - 1).end;
            let cols = h.g(touched.x0).clamp(0, hw)..h.g(touched.x1).clamp(0, hw);
            let block: Vec<u32> = rows.clone().filter(|&r| r < hh).flat_map(|r| {
                h.surface.buffer[r as usize * hw as usize..][cols.start as usize..cols.end as usize].iter().copied()
            }).collect();
            (rows, cols, block)
        });
        self.draw(op);
        if let Some(page) = &mut self.page { page.set_clip(None); }
        for (r, sy) in (touched.y0..touched.y1).enumerate() {
            let y = self.height as i32 - 1 - sy;
            let row = &mut self.buffer[sy as usize * w..][touched.x0 as usize..touched.x1 as usize];
            let old = &saved[r * tw..][..tw];
            // Put back every pel of the row outside the clip's spans.
            let mut x = touched.x0;
            for &(s, e) in clip.spans_at(y).iter().chain(std::iter::once(&(touched.x1, touched.x1))) {
                let s = s.clamp(touched.x0, touched.x1);
                if s > x {
                    let (a, b) = ((x - touched.x0) as usize, (s - touched.x0) as usize);
                    row[a..b].copy_from_slice(&old[a..b]);
                    if let (Some(h), Some((rows, cols, block))) = (self.hires.as_mut(), host_saved.as_ref()) {
                        let (hh, hw) = (h.surface.height as i32, h.surface.width as usize);
                        let bw = (cols.end - cols.start) as usize;
                        let r = (hh - h.g(y + 1)).max(rows.start)..(hh - h.g(y)).min(rows.end);
                        let c = h.g(x).max(cols.start)..h.g(s).min(cols.end);
                        for hy in r {
                            let (at, from) = (hy as usize * hw, (hy - rows.start) as usize * bw);
                            let (c0, c1) = (c.start as usize, c.end.max(c.start) as usize);
                            h.surface.buffer[at + c0..at + c1]
                                .copy_from_slice(&block[from + c0 - cols.start as usize..from + c1 - cols.start as usize]);
                        }
                    }
                }
                x = x.max(e.clamp(touched.x0, touched.x1));
            }
        }
        // The pels put back are the copy's again.
        self.snap_hires(touched);
    }

    fn apply(&mut self, op: &DrawOp) {
        match *op {
            DrawOp::Fine { ref shape, .. } => self.apply(shape),
            DrawOp::Box { x1, y1, x2, y2, color, fill, mix } => {
                let (x1, y1, x2, y2) = (self.clamp(x1), self.clamp(y1), self.clamp(x2), self.clamp(y2));
                let (left, right) = (x1.min(x2), x1.max(x2));
                let (bottom, top) = (y1.min(y2), y1.max(y2));
                let (sy0, sy1) = (self.row(top), self.row(bottom) + 1);
                if fill {
                    self.mix_rect(Rect::new(left, sy0, right + 1, sy1), color, mix);
                } else {
                    // Top and bottom rows in full, the sides between them, so
                    // no pel is mixed twice (it matters for XOR).
                    self.mix_rect(Rect::new(left, sy0, right + 1, sy0 + 1), color, mix);
                    if sy1 - 1 > sy0 {
                        self.mix_rect(Rect::new(left, sy1 - 1, right + 1, sy1), color, mix);
                    }
                    if sy1 - 1 > sy0 + 1 {
                        self.mix_rect(Rect::new(left, sy0 + 1, left + 1, sy1 - 1), color, mix);
                        if right > left {
                            self.mix_rect(Rect::new(right, sy0 + 1, right + 1, sy1 - 1), color, mix);
                        }
                    }
                }
            }
            DrawOp::Line { x1, y1, x2, y2, color, mix, style } => {
                let Some((x1, y1, x2, y2)) = self.clip_line(x1, y1, x2, y2) else { return };
                // Bresenham; each pel is visited once.
                let (dx, dy) = ((x2 - x1).abs(), (y2 - y1).abs());
                let (sx, sy) = (if x1 < x2 { 1 } else { -1 }, if y1 < y2 { 1 } else { -1 });
                let (mut x, mut y, mut err) = (x1, y1, dx - dy);
                let mut n = 0u32;
                loop {
                    if style_on(self.pel_space, style, n) {
                        self.mix_pel(x, y, color, mix);
                    }
                    n += 1;
                    if x == x2 && y == y2 { break; }
                    let e2 = 2 * err;
                    if e2 > -dy { err -= dy; x += sx; }
                    if e2 < dx { err += dx; y += sy; }
                }
            }
            DrawOp::Text { x, y, ref text, color, cjk } => {
                let spec = FontSpec { cjk, ..FontSpec::system() };
                let descent = font::metrics(spec).descent;
                self.text(x, y.saturating_add(descent), text, color, spec, Mix::Overpaint);
            }
            DrawOp::TextFont { x, y, ref text, color, font, mix } => {
                self.text(x, y, text, color, font, mix);
            }
            DrawOp::GlyphRun { ref glyphs, color, font, mix, matrix } => {
                self.glyph_run(glyphs, color, font, mix, matrix);
            }
            DrawOp::Pel { x, y, color, mix } => self.mix_pel(x, y, color, mix),
            DrawOp::Blit { x, y, w, h, ref src, rop, pattern, .. } => {
                if src.as_ref().is_some_and(|v| v.len() != w as usize * h as usize) { return; }
                // Only the part of the area on the surface (i64: x, y, w, h
                // come from the guest).
                let cols = (-(x as i64)).max(0)..(w as i64).min(self.width as i64 - x as i64);
                let rows = (-(y as i64)).max(0)..(h as i64).min(self.height as i64 - y as i64);
                for r in rows {
                    for c in cols.clone() {
                        let s = match src {
                            Some(v) => match v[r as usize * w as usize + c as usize] {
                                Some(s) => s,
                                None => continue,
                            },
                            None => 0,
                        };
                        let (px, py) = ((x as i64 + c) as i32, (y as i64 + r) as i32);
                        if let Some(i) = self.index(px, py) {
                            self.buffer[i] = rop3(rop, pattern.color_at(px, py), s, self.buffer[i]);
                        }
                    }
                }
            }
            DrawOp::Pels { x, y, w, h, ref pels } => {
                if pels.len() != w as usize * h as usize { return; }
                let (x, w) = (i64::from(x), i64::from(w));
                let cols = (-x).max(0)..w.min(i64::from(self.width) - x);
                // The row its first one is, from the top.
                let top = i64::from(self.height) - i64::from(y) - i64::from(h);
                let rows = (-top).max(0)..i64::from(h).min(i64::from(self.height) - top);
                if cols.is_empty() { return; }
                for r in rows {
                    let from = &pels[(r * w + cols.start) as usize..(r * w + cols.end) as usize];
                    let at = (top + r) as usize * self.width as usize + (x + cols.start) as usize;
                    for (to, pel) in self.buffer[at..at + from.len()].iter_mut().zip(from) { *to = pel & RGB_MASK; }
                }
            }
            DrawOp::BlitAlpha { x, y, w, h, ref argb, .. } => {
                if argb.len() != w as usize * h as usize { return; }
                let cols = (-(x as i64)).max(0)..(w as i64).min(self.width as i64 - x as i64);
                let rows = (-(y as i64)).max(0)..(h as i64).min(self.height as i64 - y as i64);
                for r in rows {
                    for c in cols.clone() {
                        let s = argb[r as usize * w as usize + c as usize];
                        let (px, py) = ((x as i64 + c) as i32, (y as i64 + r) as i32);
                        if let Some(i) = self.index(px, py) {
                            self.buffer[i] = blend_over(s, self.buffer[i]);
                        }
                    }
                }
            }
            DrawOp::Shape { ref points, closed, fill, stroke } => {
                let rule = closed.then_some(FillRule::Alternate);
                self.figures(&[(points, closed)], rule, region::Edges::Centres,
                             Self::shape_boundary(fill, stroke), fill, stroke);
            }
            DrawOp::Figures { ref figures, rule, boundary, fill, stroke } => {
                let edges = if boundary == 0 { region::Edges::TopLeft } else { region::Edges::Centres };
                self.figures(&Self::figure_slices(figures), rule, edges, boundary, fill, stroke);
            }
            DrawOp::Clear => self.buffer.fill(SURFACE_BLANK),
            DrawOp::Smooth { ref shape, color } => {
                let (x0, y0, x1, y1) = shape.pel_box();
                let (x0, x1) = (x0.max(0), x1.min(self.width as i32 - 1));
                let (y0, y1) = (y0.max(0), y1.min(self.height as i32 - 1));
                for y in y0..=y1 {
                    for x in x0..=x1 {
                        let a = shape.coverage(x, y);
                        if a == 0 { continue; }
                        if let Some(i) = self.index(x, y) {
                            self.buffer[i] = blend(color & RGB_MASK, self.buffer[i], a);
                        }
                    }
                }
            }
        }
    }

    /// The figures of a shape as used: at most [`MAX_FIGURE_POINTS`] points
    /// in all, each clamped to ±[`SHAPE_COORD_LIMIT`].
    fn shape_figures(figures: &[(&[(i32, i32)], bool)]) -> Vec<(Vec<(i32, i32)>, bool)> {
        let lim = |v: i32| v.clamp(-SHAPE_COORD_LIMIT, SHAPE_COORD_LIMIT);
        let mut left = MAX_FIGURE_POINTS;
        let mut out = Vec::new();
        for (pts, closed) in figures {
            if left == 0 { break; }
            let take: Vec<(i32, i32)> = pts.iter().take(left).map(|&(x, y)| (lim(x), lim(y))).collect();
            left -= take.len();
            out.push((take, *closed));
        }
        out
    }

    /// Screen rectangle (inside the surface) a shape can touch: its points'
    /// bounding box grown by the reach of the stroke or the boundary brush.
    fn shape_area(&self, figures: &[(&[(i32, i32)], bool)], stroke: Option<Stroke>, boundary: u32) -> Rect {
        let reach = |w: u32| w.clamp(1, MAX_BOUNDARY_WIDTH) as i32 / 2 + 1;
        let reach = stroke.map_or(0, |s| reach(s.width.min(MAX_STROKE_WIDTH)))
            .max(if boundary > 0 { reach(boundary) } else { 0 });
        let mut it = figures.iter().flat_map(|(p, _)| p.iter().copied()).take(MAX_FIGURE_POINTS);
        let lim = |v: i32| v.clamp(-SHAPE_COORD_LIMIT, SHAPE_COORD_LIMIT);
        let Some((x, y)) = it.next() else { return Rect::EMPTY };
        let (mut x0, mut x1, mut y0, mut y1) = (lim(x), lim(x), lim(y), lim(y));
        for (x, y) in it {
            let (x, y) = (lim(x), lim(y));
            (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
        }
        Rect::new(x0 - reach, self.row(y1) - reach, x1 + 1 + reach, self.row(y0) + 1 + reach)
            .intersect(&self.bounds())
    }

    /// Rasterise a [`DrawOp::Figures`] (and a [`DrawOp::Shape`], one
    /// figure): mark its pels in a mask over the area it can touch
    /// (1 = inside, 2 = outline), then paint each marked pel once.
    #[allow(clippy::too_many_arguments)]
    fn figures(&mut self, figures: &[(&[(i32, i32)], bool)], rule: Option<FillRule>, edges: region::Edges,
               boundary: u32, fill: Option<AreaFill>, stroke: Option<Stroke>) {
        const INSIDE: u8 = 1;
        const OUTLINE: u8 = 2;
        let boundary = boundary.min(MAX_BOUNDARY_WIDTH);
        let area = self.shape_area(figures, stroke, boundary);
        if area.is_empty() || (fill.is_none() && stroke.is_none()) { return; }
        let figs = Self::shape_figures(figures);
        let (aw, ah) = (area.width() as usize, area.height() as usize);
        let mut mask = vec![0u8; aw * ah];
        let height = self.height as i32;
        // Mark PM (x, y) if it lies in the area.
        let mut mark = |x: i32, y: i32, v: u8| {
            let sy = height - 1 - y;
            if x >= area.x0 && x < area.x1 && sy >= area.y0 && sy < area.y1 {
                let m = &mut mask[(sy - area.y0) as usize * aw + (x - area.x0) as usize];
                *m = (*m).max(v);
            }
        };

        // Inside: pel centres between edge crossings on each row, by the
        // rule (every figure closed for the purpose).
        if fill.is_some() && let Some(rule) = rule {
            let segs = region::fill_segments(figs.iter().map(|(p, _)| p.as_slice()));
            let mut spans = Vec::new();
            for sy in area.y0..area.y1 {
                region::scan_row(&segs, rule, edges, height - 1 - sy, &mut spans);
                for &(a, b) in &spans {
                    for x in a.max(area.x0)..=b.min(area.x1 - 1) { mark(x, height - 1 - sy, INSIDE); }
                }
            }
        }

        // Outlines: Bresenham along each segment, stamping the brush; the
        // style runs on across segments. The boundary brush marks inside
        // pels (a filled shape includes its boundary).
        let mut passes: Vec<(u8, i32, u16)> = Vec::new();
        if let Some(s) = stroke { passes.push((OUTLINE, s.width.clamp(1, MAX_STROKE_WIDTH) as i32, s.style)); }
        if fill.is_some() && boundary > 0 { passes.push((INSIDE, boundary as i32, SOLID_LINE)); }
        let pel_space = self.pel_space;
        for (value, width, style) in passes {
            let (lo, hi) = (-(width - 1) / 2, width / 2);
            let margin = width;
            let bounds = (-1 - margin, -1 - margin, self.width as i32 + margin, self.height as i32 + margin);
            let mut n = 0u32;
            for (pts, closed) in &figs {
                for seg in region::outline_segments(pts, *closed) {
                    let start = n;
                    // A styled outline drawn at a display scale stamps its
                    // brush across the segment only, not along it, so each
                    // dash keeps its length (a square brush made it a pixel
                    // longer at 2×; ADR-0159 addendum).
                    let ((sx1, sy1), (sx2, sy2)) = seg;
                    let along_x = (sx2 - sx1).abs() >= (sy2 - sy1).abs();
                    let (xs, ys) = match (style != SOLID_LINE && pel_space.is_some(), along_x) {
                        (true, true) => (0..=0, lo..=hi),
                        (true, false) => (lo..=hi, 0..=0),
                        (false, _) => (lo..=hi, lo..=hi),
                    };
                    region::walk_segment(seg, bounds, |x, y| {
                        if style_on(pel_space, style, n) {
                            for oy in ys.clone() { for ox in xs.clone() { mark(x + ox, y + oy, value); } }
                        }
                        n = n.wrapping_add(1);
                    });
                    // The next segment starts on this end point; do not count
                    // it twice. A segment wholly outside the bounds walked no
                    // pel, and has none to give back (taking one wrapped the
                    // count, and the next pel overflowed it).
                    if n != start {
                        n = n.wrapping_sub(1);
                    }
                }
            }
        }

        let w = self.width as usize;
        for (i, &m) in mask.iter().enumerate() {
            if m == 0 { continue; }
            let (x, sy) = (area.x0 + (i % aw) as i32, area.y0 + (i / aw) as i32);
            let d = &mut self.buffer[sy as usize * w + x as usize];
            match (m, stroke, fill) {
                (OUTLINE, Some(s), _) => *d = s.mix.apply(s.color, *d),
                (_, _, Some(f)) => {
                    let y = height - 1 - sy;
                    let (px, py) = pel_of(self.pel_space, x, y);
                    if f.pattern.bit(px, py) {
                        *d = f.mix.apply(f.pattern.fg, *d);
                    } else if let Some(bm) = f.back_mix {
                        *d = bm.apply(f.pattern.bg, *d);
                    }
                }
                _ => {}
            }
        }
    }

    /// [`Surface::clip_line`] against the surface grown by `margin` pels on
    /// every side, so a wide brush centred just outside still reaches in.
    fn clip_line_margin(&self, x1: i32, y1: i32, x2: i32, y2: i32, margin: i32)
                        -> Option<(i32, i32, i32, i32)> {
        let bounds = (-1 - margin, -1 - margin, self.width as i32 + margin, self.height as i32 + margin);
        region::clip_segment(((x1, y1), (x2, y2)), bounds).map(|((a, b), (c, d))| (a, b, c, d))
    }

    /// The boundary brush of a [`DrawOp::Shape`]: without a stroke, a
    /// filled shape includes its one-pel outline.
    fn shape_boundary(fill: Option<AreaFill>, stroke: Option<Stroke>) -> u32 {
        u32::from(fill.is_some() && stroke.is_none())
    }

    fn figure_slices(figures: &[(Vec<(i32, i32)>, bool)]) -> Vec<(&[(i32, i32)], bool)> {
        figures.iter().map(|(p, c)| (p.as_slice(), *c)).collect()
    }

    /// Draw `text` with its baseline on PM row `y`.
    /// Screen rectangle (inside the surface) a [`DrawOp::GlyphRun`] can
    /// touch: the box of the glyph origins grown by two line heights (one
    /// glyph's reach in any direction) scaled by the matrix.
    fn glyph_run_area(&self, glyphs: &[(char, i32, i32)], spec: FontSpec, m: glyph_transform::Matrix) -> Rect {
        if !glyph_transform::drawable(m) { return Rect::EMPTY; }
        let lim = |v: i32| v.clamp(-TEXT_COORD_LIMIT, TEXT_COORD_LIMIT);
        let mut it = glyphs.iter().take(MAX_RUN_GLYPHS).map(|&(_, x, y)| (lim(x), lim(y)));
        let Some((x, y)) = it.next() else { return Rect::EMPTY };
        let (mut x0, mut x1, mut y0, mut y1) = (x, x, y, y);
        for (x, y) in it {
            (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
        }
        let norm = (m[0].abs() + m[1].abs()).max(m[2].abs() + m[3].abs());
        let reach = (2.0 * font::metrics(spec).line_height.max(1) as f32 * norm).ceil() as i32 + 2;
        Rect::new(x0 - reach, self.row(y1) - reach, x1 + 1 + reach, self.row(y0) + 1 + reach)
            .intersect(&self.bounds())
    }

    fn glyph_run(&mut self, glyphs: &[(char, i32, i32)], color: u32, spec: FontSpec, mix: Mix,
                 m: glyph_transform::Matrix) {
        if self.width == 0 || self.height == 0 { return; }
        let (w, h) = (self.width as usize, self.height as usize);
        let paint = |p: &mut u32, cov: u8| {
            if mix == Mix::Overpaint {
                *p = font::blend(*p, color, cov);
            } else if cov >= MIX_TEXT_COVERAGE {
                *p = mix.apply(color, *p);
            }
        };
        let mut one = [0u8; 4];
        for &(ch, x, y) in glyphs.iter().take(MAX_RUN_GLYPHS) {
            let (x, y) = (x.clamp(-TEXT_COORD_LIMIT, TEXT_COORD_LIMIT), y.clamp(-TEXT_COORD_LIMIT, TEXT_COORD_LIMIT));
            let baseline = self.height as i32 - y;
            if m == glyph_transform::IDENTITY {
                let text = ch.encode_utf8(&mut one);
                font::draw_text_with(&mut self.buffer, w, h, x, baseline, text, spec, paint);
            } else {
                glyph_transform::draw_glyph(&mut self.buffer, w, h, x, baseline, ch, spec, m, paint);
            }
        }
    }

    fn text(&mut self, x: i32, y: i32, text: &str, color: u32, spec: FontSpec, mix: Mix) {
        if self.width == 0 || self.height == 0 { return; }
        let (x, y) = (x.clamp(-TEXT_COORD_LIMIT, TEXT_COORD_LIMIT),
                      y.clamp(-TEXT_COORD_LIMIT, TEXT_COORD_LIMIT));
        // PM row `y` is screen row `height - 1 - y`; glyphs rest on that row,
        // so the baseline (the boundary under it) is screen y `height - y`.
        let baseline = self.height as i32 - y;
        let (w, h) = (self.width as usize, self.height as usize);
        if mix == Mix::Overpaint {
            font::draw_text(&mut self.buffer, w, h, x, baseline, text, color, spec);
        } else {
            font::draw_text_with(&mut self.buffer, w, h, x, baseline, text, spec, |p, cov| {
                if cov >= MIX_TEXT_COVERAGE {
                    *p = mix.apply(color, *p);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The host-pixel copy (ADR-0159 step 2b): pel `i`'s cell is host
    /// pixels round(i·dp) .. round((i+1)·dp), from the bottom-left.
    fn host_at(s: &mut Surface, hx: i32, hy_from_bottom: i32) -> u32 {
        let h = s.hires().expect("a copy");
        h.buffer[(h.height as i32 - 1 - hy_from_bottom) as usize * h.width as usize + hx as usize] & RGB_MASK
    }

    #[test]
    fn a_surface_at_a_whole_scale_draws_crisp_boxes_lines_and_cells() {
        let mut s = Surface::new(10, 8);
        s.set_dp(2.0);
        assert_eq!(s.hires().map(|h| (h.width, h.height)), Some((20, 16)));
        s.draw(DrawOp::Pel { x: 3, y: 2, color: 0xFF0000, mix: Mix::Overpaint });
        assert!((6..8).all(|x| (4..6).all(|y| host_at(&mut s, x, y) == 0xFF0000)), "a pel fills its 2×2 cell");
        assert_ne!(host_at(&mut s, 8, 4), 0xFF0000);
        // A one-pel line is round(dp) host pixels thick, at its cells' start.
        s.draw(DrawOp::Line { x1: 0, y1: 6, x2: 9, y2: 6, color: 0x00FF00, mix: Mix::Overpaint, style: 0xFFFF });
        assert!((0..20).all(|x| host_at(&mut s, x, 12) == 0x00FF00 && host_at(&mut s, x, 13) == 0x00FF00));
        assert_ne!(host_at(&mut s, 0, 14), 0x00FF00);
        // An outline's sides too.
        s.draw(DrawOp::Box { x1: 1, y1: 1, x2: 5, y2: 4, color: 0x0000FF, fill: false, mix: Mix::Overpaint });
        assert_eq!((host_at(&mut s, 2, 5), host_at(&mut s, 3, 5), host_at(&mut s, 4, 5)), (0x0000FF, 0x0000FF, s.pel(2, 2).unwrap()));
        // The pels themselves are as at dp 1.
        let mut one = Surface::new(10, 8);
        for op in [DrawOp::Pel { x: 3, y: 2, color: 0xFF0000, mix: Mix::Overpaint },
                   DrawOp::Line { x1: 0, y1: 6, x2: 9, y2: 6, color: 0x00FF00, mix: Mix::Overpaint, style: 0xFFFF },
                   DrawOp::Box { x1: 1, y1: 1, x2: 5, y2: 4, color: 0x0000FF, fill: false, mix: Mix::Overpaint }] {
            one.draw(op);
        }
        assert_eq!(s.buffer, one.buffer);
    }

    #[test]
    fn cells_tile_the_copy_at_a_fractional_scale() {
        let mut s = Surface::new(7, 5);
        s.set_dp(1.5);
        assert_eq!(s.hires().map(|h| (h.width, h.height)), Some((11, 8)));
        // Every pel its own colour: every host pixel takes its cell's.
        for x in 0..7 { for y in 0..5 {
            s.draw(DrawOp::Pel { x, y, color: (x * 16 + y) as u32, mix: Mix::Overpaint });
        } }
        let h = s.hires().unwrap();
        let cell = |i: i32| (f64::from(i) * 1.5).round() as i32;
        for hx in 0..11 { for hy in 0..8 {
            let x = (0..7).find(|&x| cell(x) <= hx && hx < cell(x + 1)).unwrap();
            let y = (0..5).find(|&y| cell(y) <= hy && hy < cell(y + 1)).unwrap();
            assert_eq!(h.buffer[(7 - hy) as usize * 11 + hx as usize] & RGB_MASK, (x * 16 + y) as u32, "({hx}, {hy})");
        } }
    }

    #[test]
    fn other_operations_and_direct_writes_are_enlarged_from_the_pels() {
        let mut s = Surface::new(6, 6);
        s.set_dp(2.0);
        s.draw(DrawOp::Blit { hi_src: None, x: 1, y: 1, w: 2, h: 1, src: Some(vec![Some(0x123456), Some(0x654321)]), rop: 0xCC,
                              pattern: Pattern::solid(0) });
        assert_eq!((host_at(&mut s, 2, 2), host_at(&mut s, 3, 3), host_at(&mut s, 4, 2)), (0x123456, 0x123456, 0x654321));
        // A pel written past the drawing operations (as the VIO console
        // does) reaches the copy when it is read.
        let i = s.index(5, 5).unwrap();
        s.buffer[i] = 0xABCDEF;
        assert_eq!(host_at(&mut s, 11, 11), 0xABCDEF);
        s.put_row(0, &[0x111111; 6]);
        assert_eq!(host_at(&mut s, 0, 0), 0x111111);
    }

    #[test]
    fn text_is_drawn_again_at_the_scale() {
        let mut one = Surface::new(40, 20);
        let mut two = Surface::new(40, 20);
        two.set_dp(2.0);
        for s in [&mut one, &mut two] {
            s.draw(DrawOp::Box { x1: 0, y1: 0, x2: 39, y2: 19, color: 0xFFFFFF, fill: true, mix: Mix::Overpaint });
            s.draw(DrawOp::Text { x: 2, y: 4, text: "Hg".into(), color: 0, cjk: CjkRegion::Auto });
        }
        assert_eq!(one.buffer, two.buffer, "the pels as at dp 1");
        let ink = |b: &[u32]| b.iter().filter(|&&p| p & RGB_MASK != 0xFFFFFF).count();
        // The rows with ink, top to bottom.
        let rows = |b: &[u32], w: usize| {
            let r: Vec<usize> = b.chunks(w).enumerate().filter(|(_, row)| row.iter().any(|&p| p & RGB_MASK != 0xFFFFFF)).map(|(i, _)| i).collect();
            r.last().unwrap() - r.first().unwrap() + 1
        };
        let h = two.hires().unwrap();
        let (pels, host) = (ink(&one.buffer), ink(&h.buffer));
        assert!(pels > 0 && host > 2 * pels && host != 4 * pels, "drawn again, not enlarged: {pels} pels, {host} host pixels");
        let (tall, taller) = (rows(&one.buffer, 40), rows(&h.buffer, 80));
        assert!(taller.abs_diff(2 * tall) <= 2, "twice as tall: {tall} pel rows, {taller} host rows");
    }

    /// Rotated and sheared text at a scale is drawn again at the scaled
    /// size under its matrix (ADR-0159 addendum), not its pels enlarged:
    /// the cells along the glyphs' edges hold more than one value, and
    /// the pels are as at dp 1.
    #[test]
    fn transformed_text_is_drawn_again_at_the_scale() {
        let (c, s45) = (std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2);
        for matrix in [[c, -s45, s45, c], [1.0, 0.5, 0.0, 1.0]] {
            let mut one = Surface::new(40, 30);
            let mut two = Surface::new(40, 30);
            two.set_dp(2.0);
            let run = DrawOp::GlyphRun { glyphs: vec![('W', 8, 8), ('x', 18, 14)], color: 0, font: FontSpec::system(),
                                         mix: Mix::Overpaint, matrix };
            for s in [&mut one, &mut two] {
                s.draw(DrawOp::Box { x1: 0, y1: 0, x2: 39, y2: 29, color: 0xFFFFFF, fill: true, mix: Mix::Overpaint });
                s.draw(run.clone());
            }
            assert_eq!(one.buffer, two.buffer, "{matrix:?}: the pels as at dp 1");
            assert!(one.buffer.iter().any(|&p| p & RGB_MASK != 0xFFFFFF), "{matrix:?}: drawn");
            let h = two.hires().unwrap();
            let at = |x: usize, y: usize| h.buffer[y * 80 + x] & RGB_MASK;
            let split = (0..40).flat_map(|px| (0..30).map(move |py| (px, py))).filter(|&(px, py)| {
                let v = [at(2 * px, 2 * py), at(2 * px + 1, 2 * py), at(2 * px, 2 * py + 1), at(2 * px + 1, 2 * py + 1)];
                v.iter().any(|&x| x != v[0])
            }).count();
            assert!(split > 10, "{matrix:?}: drawn again inside the cells ({split} cells split)");
        }
    }

    #[test]
    fn clipping_and_scrolling_keep_the_copy_in_step() {
        let mut s = Surface::new(8, 4);
        s.set_dp(2.0);
        // Only the left half may be drawn.
        let clip = Region::rect(region::RRect::new(0, 0, 4, 4));
        s.draw_clipped(DrawOp::Box { x1: 0, y1: 0, x2: 7, y2: 3, color: 0x00FF00, fill: true, mix: Mix::Overpaint }, Some(&clip));
        assert_eq!((host_at(&mut s, 7, 3), host_at(&mut s, 8, 3)), (0x00FF00, SURFACE_BLANK & RGB_MASK));
        assert_eq!(s.pel(4, 1), Some(SURFACE_BLANK & RGB_MASK));
        // A scroll at a whole scale moves the host pixels by dp per pel.
        s.draw(DrawOp::Pel { x: 0, y: 0, color: 0xFF0000, mix: Mix::Overpaint });
        s.scroll(0, 0, 8, 4, 2, 0);
        assert_eq!((host_at(&mut s, 4, 0), host_at(&mut s, 5, 1)), (0xFF0000, 0xFF0000));
        assert_eq!(s.pel(2, 0), Some(0xFF0000));
    }

    /// Host pixels put over pels stay: the pels written directly there
    /// are not enlarged over them; other pels still are.
    #[test]
    fn host_pixels_put_over_pels_stay() {
        let mut s = Surface::new(4, 2);
        s.set_dp(1.5);
        s.put_span(0, 1, &[0x112233; 4]);
        s.put_span(0, 0, &[0x445566; 4]);
        let r = Rect::at(0, 0, 2, 1);
        let hr = s.hires_rect(r);
        s.put_hires(r, &vec![0x00ABCD; (hr.width() * hr.height()) as usize], hr.width() as usize);
        let h = s.hires().expect("a copy");
        assert_eq!(h.buffer[(hr.y0 * h.width as i32 + hr.x0) as usize] & RGB_MASK, 0x00ABCD);
        assert_eq!(h.buffer[((h.height - 1) * h.width) as usize] & RGB_MASK, 0x445566, "the bottom row enlarged");
        assert!(s.take_changes().iter().any(|c| !c.intersect(&r).is_empty()), "a change to show");
    }

    /// A picture with a larger render is drawn from it at a scale: its
    /// host pixels are the render's, not the pels enlarged; without one,
    /// the pels are enlarged.
    #[test]
    fn pictures_with_a_larger_render_draw_it_at_a_scale() {
        let hi = Arc::new(HostImage { w: 2, h: 2, argb: vec![0xFFFF_0000, 0xFF00_FF00, 0xFF00_00FF, 0xFFFF_FFFF] });
        let mut s = Surface::new(2, 2);
        s.set_dp(2.0);
        s.draw(DrawOp::BlitAlpha { x: 0, y: 0, w: 1, h: 1, argb: vec![0xFF12_3456], hi: Some(hi) });
        assert_eq!(s.pel(0, 0), Some(0x123456), "the pels as before");
        // The render's top row at the cell's top, host row 1 from the bottom.
        assert_eq!((host_at(&mut s, 0, 1), host_at(&mut s, 1, 1)), (0xFF0000, 0x00FF00));
        assert_eq!((host_at(&mut s, 0, 0), host_at(&mut s, 1, 0)), (0x0000FF, 0xFFFFFF));
        s.draw(DrawOp::BlitAlpha { x: 1, y: 1, w: 1, h: 1, argb: vec![0xFF65_4321], hi: None });
        assert_eq!((host_at(&mut s, 2, 2), host_at(&mut s, 3, 3)), (0x654321, 0x654321), "enlarged");
    }

    /// The controls' anti-aliased shapes are drawn again at the scale: a
    /// disc's soft edge is as wide as at 1, not a doubled pel.
    #[test]
    fn smooth_shapes_are_drawn_at_the_scale() {
        let disc = SmoothShape::Disc { cx: 4.0, cy: 4.0, r: 3.0 };
        let mut one = Surface::new(8, 8);
        one.draw(DrawOp::Smooth { shape: disc.clone(), color: 0 });
        let mut two = Surface::new(8, 8);
        two.set_dp(2.0);
        two.draw(DrawOp::Smooth { shape: disc, color: 0 });
        let h = two.hires().expect("a copy");
        let soft = |b: &[u32]| b.iter().filter(|&&p| { let p = p & RGB_MASK; p != 0 && p != SURFACE_BLANK & RGB_MASK }).count();
        let (s1, s2) = (soft(&one.buffer), soft(&h.buffer));
        assert!(s2 > s1 && s2 < 4 * s1, "the edge drawn again, not enlarged: {s1} pels, {s2} host pixels");
    }

    /// A solid diagonal line is drawn between the cells at the scale with
    /// a brush as wide as a cell, not as enlarged steps.
    #[test]
    fn diagonal_lines_are_drawn_at_the_scale() {
        let mut s = Surface::new(8, 8);
        s.set_dp(2.0);
        s.draw(DrawOp::Line { x1: 0, y1: 0, x2: 7, y2: 3, color: 0xFF0000, mix: Mix::Overpaint, style: SOLID_LINE });
        let h = s.hires().expect("a copy");
        let red = |x: usize, y: usize| h.buffer[(h.height as usize - 1 - y) * h.width as usize + x] & RGB_MASK == 0xFF0000;
        // Each host column holds the line two pixels thick, and some pair of
        // neighbouring columns differ in height (a step half a cell high).
        let tops: Vec<usize> = (0..16).map(|x| (0..16).filter(|&y| red(x, y)).max().expect("drawn")).collect();
        assert!((0..16).all(|x| (0..16).filter(|&y| red(x, y)).count() >= 2));
        assert!(tops.windows(2).any(|w| w[0] != w[1]) && tops.windows(2).any(|w| w[0] == w[1]));
        assert!(tops.iter().enumerate().any(|(x, &t)| x % 2 == 1 && t != tops[x - 1]), "a step inside a cell: {tops:?}");
    }

    /// Pels written past the operations are enlarged into the copy before
    /// an operation over the same rows takes them into its snapshot (code
    /// review 2026-12-09: a text band left them out of the copy for good).
    #[test]
    fn pels_put_before_a_drawing_reach_the_copy() {
        for clip in [None, Some(Region::rect(region::RRect::new(0, 0, 3, 4)))] {
            let mut s = Surface::new(8, 4);
            s.set_dp(2.0);
            s.put_span(6, 2, &[0x00ABCD; 2]);
            s.draw_clipped(DrawOp::Text { x: 0, y: 1, text: "i".into(), color: 0, cjk: CjkRegion::Auto }, clip.as_ref());
            assert_eq!(host_at(&mut s, 13, 5), 0x00ABCD, "clipped: {}", clip.is_some());
        }
        // And before a scroll moves them, at a whole scale.
        let mut s = Surface::new(8, 4);
        s.set_dp(2.0);
        s.put_span(0, 0, &[0x00ABCD; 2]);
        s.scroll(0, 0, 8, 4, 0, 2);
        assert_eq!(host_at(&mut s, 1, 5), 0x00ABCD);
    }

    /// At 1.5 the cells are 2 and 1 host pixels wide: a one-pel line or
    /// outline stays inside its own cells (code review 2026-12-09).
    #[test]
    fn one_pel_lines_stay_in_their_cells_at_a_fractional_scale() {
        let mut s = Surface::new(4, 4);
        s.set_dp(1.5);
        // Pel 1 is host pixel 2 alone (g: 0, 2, 3, 5, 6).
        s.draw(DrawOp::Line { x1: 0, y1: 1, x2: 3, y2: 1, color: 0xFF0000, mix: Mix::Overpaint, style: SOLID_LINE });
        s.draw(DrawOp::Line { x1: 1, y1: 0, x2: 1, y2: 0, color: 0x00FF00, mix: Mix::Overpaint, style: SOLID_LINE });
        s.draw(DrawOp::Box { x1: 0, y1: 0, x2: 1, y2: 3, color: 0x0000FF, fill: false, mix: Mix::Overpaint });
        s.draw(DrawOp::Line { x1: 2, y1: 2, x2: 3, y2: 3, color: 0xFFFF00, mix: Mix::Overpaint, style: SOLID_LINE });
        let h = s.hires().expect("a copy");
        let (hw, hh, buf) = (h.width as i32, h.height as i32, h.buffer.clone());
        let at = |x: i32, y: i32| buf[(hh - 1 - y) as usize * hw as usize + x as usize] & RGB_MASK;
        // The line on pel row 1 is host row 2; host row 3 is pel row 2's.
        assert_eq!(at(4, 2), 0xFF0000);
        assert_ne!(at(4, 3), 0xFF0000, "row 2's cell");
        // The box's right side on pel column 1 is host column 2 alone.
        assert_eq!(at(2, 4), 0x0000FF);
        assert_ne!(at(3, 4), 0x0000FF, "column 2's cell");
        // The diagonal ends in pel (3, 3): host 5, 5 alone, the edge.
        assert!((0..hw).all(|x| (0..hh).all(|y| at(x, y) != 0xFFFF00 || (x >= 3 && y >= 3))));
        // Every host pixel matches its pel: nothing spilled.
        for py in 0..4 {
            for px in 0..4 {
                let p = s.pel(px, py).expect("inside");
                let g = |i: i32| (f64::from(i) * 1.5).round() as i32;
                for hy in g(py)..g(py + 1) {
                    for hx in g(px)..g(px + 1) {
                        if p != 0xFFFF00 && at(hx, hy) == 0xFFFF00 { panic!("spill at {hx},{hy}"); }
                    }
                }
            }
        }
    }

    /// A part of a resampling is that part of the whole; a picture far
    /// larger than the surface is resampled only where it lands (code
    /// review 2026-12-09).
    #[test]
    fn pictures_are_resampled_only_where_they_land() {
        let src: Vec<u32> = (0..64).map(|i| 0xFF00_0000 | (i * 0x0003_0405)).collect();
        let whole = resample_argb(&src, (8, 8), (13, 11));
        let part = resample_argb_part(&src, (8, 8), (13, 11), (3..9, 2..7));
        let cut: Vec<u32> = (2..7).flat_map(|y| whole[y * 13 + 3..y * 13 + 9].iter().copied()).collect();
        assert_eq!(part, cut);
        assert_eq!(resample_argb_part(&src, (8, 8), (8, 8), (1..3, 0..1)), src[1..3].to_vec());
        // 8192 pels at dp 4 would be 32768² host pixels: only the surface's are made.
        let mut s = Surface::new(4, 4);
        s.set_dp(4.0);
        let hi = Arc::new(HostImage { w: 2, h: 2, argb: vec![0xFFFF_0000; 4] });
        s.draw(DrawOp::BlitAlpha { x: -4000, y: -4000, w: 8192, h: 8192, argb: Vec::new(), hi: Some(hi) });
        assert_eq!(host_at(&mut s, 15, 15), 0xFF0000);
    }

    /// Shapes and figures with solid outlines and fills are drawn again at
    /// the scale (ADR-0159 addendum): a slanted edge steps inside cells; a
    /// rectangle by the top-left rule fills exactly its pels' cells;
    /// nothing lands past the cells the pels changed; a patterned fill is
    /// its pels enlarged.
    #[test]
    fn shapes_and_figures_are_drawn_at_the_scale() {
        let solid = Some(AreaFill { pattern: Pattern { rows: [0xFF; 8], fg: 0xFF0000, bg: 0, origin: (0, 0) },
                                    mix: Mix::Overpaint, back_mix: None });
        let tri = vec![(1, 1), (14, 1), (1, 12)];
        let mut s = Surface::new(16, 16);
        s.set_dp(2.0);
        s.draw(DrawOp::Shape { points: tri.clone(), closed: true, fill: solid, stroke: None });
        let h = s.hires().expect("a copy");
        let (hw, hh, buf) = (h.width as i32, h.height as i32, h.buffer.clone());
        let red = |x: i32, y: i32| buf[(hh - 1 - y) as usize * hw as usize + x as usize] & RGB_MASK == 0xFF0000;
        // Some cell along the slanted edge is split: drawn at the scale.
        let split = (0..16).any(|py| (0..16).any(|px| {
            let n = [(0, 0), (1, 0), (0, 1), (1, 1)].iter().filter(|(dx, dy)| red(2 * px + dx, 2 * py + dy)).count();
            n == 1 || n == 2 || n == 3
        }));
        assert!(split, "the edge steps inside cells");
        // Nothing past the cells the shape can touch (its box and the
        // brush's reach, pels 0 to 15 across and 0 to 13 up), and about the
        // pels' area (a slanted edge's brush lies a half pel to one side).
        let red_pels = (0..16).flat_map(|y| (0..16).map(move |x| (x, y))).filter(|&(x, y)| s.pel(x, y) == Some(0xFF0000)).count();
        let mut red_host = 0;
        for y in 0..hh { for x in 0..hw {
            if red(x, y) {
                red_host += 1;
                assert!(x / 2 <= 15 && y / 2 <= 13, "host {x},{y} past the shape's cells");
            }
        } }
        assert!(red_host * 100 >= red_pels * 4 * 85 && red_host * 100 <= red_pels * 4 * 115, "{red_host} host pixels for {red_pels} pels");
        // A rectangle by the top-left rule: exactly its pels' cells.
        let mut r = Surface::new(8, 8);
        r.set_dp(1.5);
        let rect = vec![(1, 1), (5, 1), (5, 4), (1, 4)];
        r.draw(DrawOp::Figures { figures: vec![(rect, true)], rule: Some(FillRule::Alternate), boundary: 0, fill: solid, stroke: None });
        let pels: Vec<Option<u32>> = (0..8).flat_map(|y| (0..8).map(move |x| (x, y))).map(|(x, y)| r.pel(x, y)).collect();
        let host = r.hires().expect("a copy");
        let g = |i: i32| (f64::from(i) * 1.5).round() as i32;
        for py in 0..8 { for px in 0..8 {
            let want = pels[(py * 8 + px) as usize].unwrap();
            for y in g(py)..g(py + 1) { for x in g(px)..g(px + 1) {
                assert_eq!(host.buffer[(host.height as i32 - 1 - y) as usize * host.width as usize + x as usize] & RGB_MASK,
                           want, "pel {px},{py}");
            } }
        } }
        // A patterned fill is drawn at the scale too, its pattern in pels
        // (ADR-0159 addendum): inside the shape each cell is one colour,
        // the pattern's, while the edge steps inside cells.
        let mut p = Surface::new(16, 16);
        p.set_dp(2.0);
        let checker = Some(AreaFill { pattern: Pattern { rows: [0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55], fg: 0xFF0000, bg: 0, origin: (0, 0) },
                                      mix: Mix::Overpaint, back_mix: None });
        p.draw(DrawOp::Shape { points: tri.clone(), closed: true, fill: checker, stroke: None });
        let pel = |x: i32, y: i32| p.pel(x, y);
        let pels: Vec<Option<u32>> = (0..16).flat_map(|y| (0..16).map(move |x| (x, y))).map(|(x, y)| pel(x, y)).collect();
        let h = p.hires().expect("a copy");
        let at = |x: i32, y: i32| h.buffer[(h.height as i32 - 1 - y) as usize * h.width as usize + x as usize] & RGB_MASK;
        // Well inside the triangle (pels 3..8 up and across): each cell its pel's colour.
        for py in 3..6 { for px in 3..8 {
            let want = pels[(py * 16 + px) as usize].unwrap();
            assert!((0..2).all(|dy| (0..2).all(|dx| at(2 * px + dx, 2 * py + dy) == want)), "pel {px},{py}");
        } }
        assert!(pels.contains(&Some(0xFF0000)) && pels.contains(&Some(SURFACE_BLANK & RGB_MASK)), "a checker");
    }

    /// Other mixes at a scale (ADR-0159 addendum): XOR drawn twice puts the
    /// host copy back as it was (each pixel painted once: an outline's
    /// corners, a diagonal's brush), and an XOR outline is drawn at the
    /// scale, not its pels enlarged.
    #[test]
    fn xor_drawings_at_a_scale_undo_themselves() {
        let solid = Some(AreaFill { pattern: Pattern { rows: [0xFF; 8], fg: 0x00FF00, bg: 0, origin: (0, 0) },
                                    mix: Mix::Xor, back_mix: None });
        let ops = [
            DrawOp::Box { x1: 2, y1: 3, x2: 17, y2: 12, color: 0xFFFFFF, fill: false, mix: Mix::Xor },
            DrawOp::Line { x1: 1, y1: 1, x2: 18, y2: 13, color: 0xFF00FF, mix: Mix::Xor, style: SOLID_LINE },
            DrawOp::Shape { points: vec![(3, 3), (16, 4), (8, 14)], closed: true, fill: solid, stroke: None },
            DrawOp::Line { x1: 0, y1: 7, x2: 19, y2: 9, color: 0xFFFF00, mix: Mix::Xor, style: 0xCCCC },
        ];
        for dp in [1.5f32, 2.0] {
            for op in &ops {
                let mut s = Surface::new(20, 16);
                s.set_dp(dp);
                s.draw(DrawOp::Box { x1: 0, y1: 0, x2: 19, y2: 15, color: 0x204060, fill: true, mix: Mix::Overpaint });
                let before = s.hires().expect("a copy").buffer.clone();
                s.draw(op.clone());
                let once = s.hires().expect("a copy").buffer.clone();
                s.draw(op.clone());
                let twice = s.hires().expect("a copy").buffer.clone();
                assert_ne!(once, before, "dp {dp}: {op:?} drew something");
                assert_eq!(twice, before, "dp {dp}: {op:?} twice is undone");
            }
        }
        // At 2× an XOR outline's sides are 2 host pixels, exactly.
        let mut s = Surface::new(20, 16);
        s.set_dp(2.0);
        s.draw(DrawOp::Box { x1: 2, y1: 3, x2: 17, y2: 12, color: 0xFFFFFF, fill: false, mix: Mix::Xor });
        let h = s.hires().expect("a copy");
        let at = |x: i32, y: i32| h.buffer[(h.height as i32 - 1 - y) as usize * h.width as usize + x as usize] & RGB_MASK;
        let lit = |x: i32, y: i32| at(x, y) != (SURFACE_BLANK & RGB_MASK);
        assert!(lit(4, 15) && lit(5, 15) && !lit(6, 15) && !lit(3, 15), "the left side: host columns 4 and 5");
        // An XOR diagonal at 2× steps inside cells: drawn at the scale.
        let mut d = Surface::new(20, 16);
        d.set_dp(2.0);
        d.draw(DrawOp::Line { x1: 0, y1: 0, x2: 19, y2: 7, color: 0xFFFFFF, mix: Mix::Xor, style: SOLID_LINE });
        let h = d.hires().expect("a copy");
        let lit = |x: i32, y: i32| h.buffer[(h.height as i32 - 1 - y) as usize * h.width as usize + x as usize] & RGB_MASK
            != (SURFACE_BLANK & RGB_MASK);
        let split = (0..20).any(|px| (0..16).any(|py| {
            let n = [(0, 0), (1, 0), (0, 1), (1, 1)].iter().filter(|(dx, dy)| lit(2 * px + dx, 2 * py + dy)).count();
            (1..=3).contains(&n)
        }));
        assert!(split, "the XOR diagonal steps inside cells");
    }

    /// A raster-operation blit at a scale (ADR-0159 addendum) is applied
    /// to each host pixel: DSTINVERT over a diagonal drawn at the scale
    /// inverts every pixel, keeping the detail inside the cells, and twice
    /// puts the copy back; a source's host pixels, when the blit carries
    /// them at the scale, are copied as they are, and ones of the wrong
    /// size are left for the pels.
    #[test]
    fn blits_at_a_scale_are_applied_to_the_host_pixels() {
        for dp in [1.5f32, 2.0] {
            let mut s = Surface::new(20, 16);
            s.set_dp(dp);
            s.draw(DrawOp::Line { x1: 0, y1: 0, x2: 19, y2: 7, color: 0xFF0000, mix: Mix::Overpaint, style: SOLID_LINE });
            let rgb = |b: &[u32]| b.iter().map(|p| p & RGB_MASK).collect::<Vec<_>>();
            let before = rgb(&s.hires().expect("a copy").buffer);
            let invert = DrawOp::Blit { x: 0, y: 0, w: 20, h: 16, src: None, rop: 0x55, pattern: Pattern::solid(0), hi_src: None };
            s.draw(invert.clone());
            let once = rgb(&s.hires().expect("a copy").buffer);
            assert!(once.iter().zip(&before).all(|(a, b)| *a == !b & RGB_MASK), "dp {dp}: every host pixel inverted");
            s.draw(invert);
            assert_eq!(rgb(&s.hires().expect("a copy").buffer), before, "dp {dp}: twice puts it back");
        }
        // At 2× the diagonal's cells hold both colours, so inverting the
        // enlarged pels would have lost them.
        let mut s = Surface::new(4, 4);
        s.set_dp(2.0);
        let src = || Some(vec![Some(0x111111), Some(0x222222)]);
        let at = |w, h, argb: Vec<u32>, (x, y, tw, th)| Some(HostSource {
            whole: (i64::from(w), i64::from(h)), left: 0, bottom: 0,
            image: Arc::new(HostImage { w, h, argb }), x, y, w: tw, h: th });
        let blit = |s: &mut Surface, hi_src| s.draw(DrawOp::Blit { x: 1, y: 1, w: 2, h: 1, src: src(), rop: 0xCC,
                                                                  pattern: Pattern::solid(0), hi_src });
        blit(&mut s, at(4, 2, (0..8).map(|i| 0x010101 * i).collect(), (1, 1, 2, 1)));
        // Host rows 2 and 3 from the bottom; the image's top row is row 3.
        assert_eq!((2..6).map(|x| host_at(&mut s, x, 3)).collect::<Vec<_>>(), vec![0, 0x010101, 0x020202, 0x030303]);
        assert_eq!((2..6).map(|x| host_at(&mut s, x, 2)).collect::<Vec<_>>(), vec![0x040404, 0x050505, 0x060606, 0x070707]);
        assert_eq!(s.pel(1, 1), Some(0x111111), "the pels are the source's pels");
        // A source of another size is stretched over the target's host
        // pixels (a stretched blit, or cells of another size at 1.5).
        blit(&mut s, at(2, 1, vec![0x0A0A0A, 0x0B0B0B], (1, 1, 2, 1)));
        assert_eq!((2..6).map(|x| host_at(&mut s, x, 2)).collect::<Vec<_>>(), vec![0x0A0A0A, 0x0A0A0A, 0x0B0B0B, 0x0B0B0B]);
        // It spans the blit's whole target, of which only a part is drawn.
        blit(&mut s, at(4, 1, vec![1, 2, 3, 4], (0, 1, 4, 1)));
        assert_eq!((2..6).map(|x| host_at(&mut s, x, 2)).collect::<Vec<_>>(), vec![2, 2, 3, 3], "its middle half");
        // At 1.5 the target's host pixels take the source's in proportion.
        let mut f = Surface::new(4, 4);
        f.set_dp(1.5);
        f.draw(DrawOp::Blit { x: 0, y: 0, w: 2, h: 1, src: src(), rop: 0xCC, pattern: Pattern::solid(0),
                              hi_src: at(3, 2, vec![5, 6, 7, 5, 6, 7], (0, 0, 2, 1)) });
        assert_eq!((0..3).map(|x| host_at(&mut f, x, 0)).collect::<Vec<_>>(), vec![5, 6, 7]);
        // An image of the source's right half: the left half's host pixels
        // take its edge.
        let Some(half) = at(2, 1, vec![8, 9], (1, 1, 2, 1)) else { unreachable!() };
        blit(&mut s, Some(HostSource { left: 2, whole: (4, 1), ..half }));
        assert_eq!((2..6).map(|x| host_at(&mut s, x, 2)).collect::<Vec<_>>(), vec![8, 8, 8, 9]);
        // A source of no size is left for the pels.
        blit(&mut s, at(0, 0, Vec::new(), (1, 1, 2, 1)));
        assert_eq!((2..6).map(|x| host_at(&mut s, x, 2)).collect::<Vec<_>>(), vec![0x111111, 0x111111, 0x222222, 0x222222]);
    }

    /// A surface's host pixels as a blit's source: the block under the
    /// pels, at a whole or fractional scale (its host size following the
    /// cells); none off the surface or without a copy.
    #[test]
    fn host_blocks_follow_their_cells_at_any_scale() {
        let mut s = Surface::new(6, 4);
        s.set_dp(2.0);
        s.draw(DrawOp::Pel { x: 2, y: 1, color: 0xABCDEF, mix: Mix::Overpaint });
        let b = s.host_block(2, 1, 2, 2).expect("a block");
        assert_eq!((b.w, b.h), (4, 4));
        assert_eq!(b.argb[2 * 4] & RGB_MASK, 0xABCDEF, "the pel's cell is the bottom-left");
        assert!(s.host_block(5, 0, 2, 1).is_none(), "off the surface");
        let mut f = Surface::new(6, 4);
        f.set_dp(1.5);
        let b = f.host_block(0, 0, 2, 2).expect("a block at 1.5");
        assert_eq!((b.w, b.h), (3, 3), "two pels' cells are 3 host pixels");
        let b = f.host_block(1, 1, 1, 1).expect("one pel");
        assert_eq!((b.w, b.h), (1, 1), "pel 1's cell is host pixels 2..3 (rounded)");
        assert!(Surface::new(6, 4).host_block(0, 0, 2, 2).is_none(), "no copy at 1");
    }

    /// A source rectangle past its surface's edge gives the part on it and
    /// where that lies in the whole; one wholly off it, or far too large,
    /// gives none.
    #[test]
    fn a_source_past_the_edge_gives_the_part_on_the_surface() {
        let mut s = Surface::new(6, 4);
        s.set_dp(1.5);
        let onto = (10, 20, 30, 40);
        let h = s.host_source((-2, 1, 4, 5), onto).expect("a part");
        assert_eq!((h.x, h.y, h.w, h.h), (10, 20, 30, 40), "the whole target");
        assert_eq!((h.image.w, h.image.h), (3, 4), "pels 0..2 and 1..4");
        assert_eq!((h.left, h.bottom, h.whole), (3, 0, (6, 7)));
        let h = s.host_source((0, 0, 6, 4), onto).expect("all of it");
        assert_eq!((h.left, h.bottom, h.whole), (0, 0, (i64::from(h.image.w), i64::from(h.image.h))));
        assert!(s.host_source((6, 0, 3, 3), onto).is_none(), "off the surface");
        assert!(s.host_source((0, 0, MAX_HOST_SOURCE, 1), onto).is_none(), "too large");
        assert!(s.host_source((i64::MAX, 0, 2, 1), onto).is_none());
        assert!(Surface::new(6, 4).host_source((0, 0, 2, 2), onto).is_none(), "no copy at 1");
    }

    /// A picture covers the finer pixels of what was drawn at the scale,
    /// also in pels that keep their colour.
    #[test]
    fn a_picture_covers_what_was_drawn_at_the_scale() {
        let mut s = Surface::new(20, 20);
        s.set_dp(2.0);
        s.draw(DrawOp::Line { x1: 1, y1: 1, x2: 17, y2: 11, color: 0, mix: Mix::Overpaint, style: SOLID_LINE });
        let pels: Vec<u32> = (0..20).rev().flat_map(|y| s.row_pels(y).unwrap()).collect();
        let copy = |s: &mut Surface| s.hires().unwrap().buffer.clone();
        let before = copy(&mut s);
        s.draw(DrawOp::Pels { x: 0, y: 0, w: 20, h: 20, pels: pels.clone() });
        let after = copy(&mut s);
        assert!(before != after, "the line was finer than its pels");
        for (i, p) in after.iter().enumerate() { assert_eq!(*p, pels[i / 40 / 2 * 20 + i % 40 / 2], "{i}"); }
    }

    /// A styled outline of a shape at a scale keeps its dashes' length:
    /// its brush is stamped across each segment, not along it (ADR-0159
    /// addendum).
    #[test]
    fn styled_outlines_keep_their_dash_length_at_the_scale() {
        let mut s = Surface::new(40, 16);
        s.set_dp(2.0);
        let stroke = Some(Stroke { color: 0xFF0000, mix: Mix::Overpaint, style: 0xF0F0, width: 1 });
        s.draw(DrawOp::Shape { points: vec![(0, 2), (39, 2), (39, 12), (0, 12)], closed: true, fill: None, stroke });
        let h = s.hires().expect("a copy");
        // The bottom edge, pel row 2: host rows 4 and 5.
        let row: Vec<bool> = (0..80).map(|x| h.buffer[(h.height as usize - 1 - 4) * h.width as usize + x] & RGB_MASK == 0xFF0000).collect();
        let mut runs = Vec::new();
        let mut start = 0;
        for x in 1..=row.len() {
            if x == row.len() || row[x] != row[start] { runs.push((row[start], x - start)); start = x; }
        }
        // Inside the edge (its ends meet the sides): 8-pixel dashes and gaps.
        assert!(runs.len() >= 8, "dashes: {runs:?}");
        assert!(runs[1..runs.len() - 1].iter().all(|&(_, n)| n == 8), "8 host pixels each: {runs:?}");
    }

    /// A styled line at a scale keeps its pattern in pels: a 4-on, 4-off
    /// line's dashes are 8 host pixels long at 2× (ADR-0159 addendum).
    #[test]
    fn styled_lines_keep_their_pel_spacing_at_the_scale() {
        let mut s = Surface::new(40, 8);
        s.set_dp(2.0);
        s.draw(DrawOp::Line { x1: 0, y1: 4, x2: 39, y2: 4, color: 0xFF0000, mix: Mix::Overpaint, style: 0xF0F0 });
        let h = s.hires().expect("a copy");
        let row: Vec<bool> = (0..80).map(|x| h.buffer[(h.height as usize - 1 - 8) * h.width as usize + x] & RGB_MASK == 0xFF0000).collect();
        // Runs of drawn and blank host pixels.
        let mut runs = Vec::new();
        let mut start = 0;
        for x in 1..=row.len() {
            if x == row.len() || row[x] != row[start] { runs.push((row[start], x - start)); start = x; }
        }
        assert!(runs.len() >= 8, "dashes: {runs:?}");
        assert!(runs[..runs.len() - 1].iter().all(|&(_, n)| n == 8), "dashes 8 host pixels long: {runs:?}");
    }

    /// An arc with its exact points (`DrawOp::Fine`) draws its pels as
    /// the plain shape does, and at a scale a different, smoother curve
    /// through the exact points, inside the shape's cells (ADR-0159
    /// addendum).
    #[test]
    fn arcs_with_exact_points_are_smooth_at_the_scale() {
        let stroke = Some(Stroke { color: 0xFF0000, mix: Mix::Overpaint, style: SOLID_LINE, width: 1 });
        let exact: Vec<(f32, f32)> = (0..64).map(|i| {
            let t = std::f32::consts::TAU * i as f32 / 64.0;
            (20.0 + 15.3 * t.cos(), 20.0 + 15.3 * t.sin())
        }).collect();
        let mut pels: Vec<(i32, i32)> = exact.iter().map(|&(x, y)| (x.round() as i32, y.round() as i32)).collect();
        pels.dedup();
        let shape = DrawOp::Shape { points: pels, closed: true, fill: None, stroke };
        let draw = |op: DrawOp| {
            let mut s = Surface::new(40, 40);
            s.set_dp(2.0);
            s.draw(op);
            let pels: Vec<u32> = s.buffer.clone();
            let host = s.hires().expect("a copy").buffer.clone();
            (pels, host)
        };
        let (plain_pels, plain_host) = draw(shape.clone());
        let (fine_pels, fine_host) = draw(DrawOp::Fine { shape: Box::new(shape), points: vec![exact] });
        assert_eq!(plain_pels, fine_pels, "the pels as before");
        assert_ne!(plain_host, fine_host, "a curve through the exact points at the scale");
        // Inside the shape's cells: no red host pixel in the outer frame.
        let red = |i: usize| fine_host[i] & RGB_MASK == 0xFF0000;
        assert!((0..80).all(|x| !red(x) && !red(79 * 80 + x)), "nothing on the edges");
    }

    /// Figures (an area of two arcs) with their exact points draw the
    /// pels as the plain figures do, and at a scale another picture through
    /// the exact points (ADR-0159 addendum).
    #[test]
    fn figures_with_exact_points_are_smooth_at_the_scale() {
        let circle = |cx: f32, cy: f32, r: f32| -> Vec<(f32, f32)> {
            (0..48).map(|i| { let t = std::f32::consts::TAU * i as f32 / 48.0; (cx + r * t.cos(), cy + r * t.sin()) }).collect()
        };
        let exact = vec![circle(12.0, 12.0, 9.3), circle(28.0, 20.0, 7.6)];
        let pels: Vec<(Vec<(i32, i32)>, bool)> = exact.iter().map(|e| {
            let mut p: Vec<(i32, i32)> = e.iter().map(|&(x, y)| (x.round() as i32, y.round() as i32)).collect();
            p.dedup();
            (p, true)
        }).collect();
        let fill = Some(AreaFill { pattern: Pattern { rows: [0xFF; 8], fg: 0x0000FF, bg: 0, origin: (0, 0) },
                                   mix: Mix::Overpaint, back_mix: None });
        let figures = DrawOp::Figures { figures: pels, rule: Some(FillRule::Alternate), boundary: 1, fill, stroke: None };
        let draw = |op: DrawOp| {
            let mut s = Surface::new(40, 32);
            s.set_dp(2.0);
            s.draw(op);
            (s.buffer.clone(), s.hires().expect("a copy").buffer.clone())
        };
        let (plain_pels, plain_host) = draw(figures.clone());
        let (fine_pels, fine_host) = draw(DrawOp::Fine { shape: Box::new(figures), points: exact });
        assert_eq!(plain_pels, fine_pels, "the pels as before");
        assert_ne!(plain_host, fine_host, "the curves through the exact points at the scale");
    }

    /// Resampling averages by alpha: a transparent pixel lends no colour.
    #[test]
    fn resampling_weighs_colours_by_alpha() {
        assert_eq!(resample_argb(&[0xFFFF_0000, 0x0000_00FF], (2, 1), (1, 1)), vec![0x80FF_0000]);
        assert_eq!(resample_argb(&[0xFF10_2030], (1, 1), (2, 2)), vec![0xFF10_2030; 4], "enlarged: the pixel under each");
    }

    #[test]
    fn scale_one_keeps_no_copy() {
        let mut s = Surface::new(4, 4);
        s.set_dp(1.0);
        assert!(s.hires().is_none());
        s.set_dp(2.0);
        s.resize(5, 3);
        assert_eq!(s.hires().map(|h| (h.width, h.height)), Some((10, 6)), "a resize keeps the scale");
    }

    /// BlitAlpha blends source over: alpha 0 keeps the surface, 255
    /// replaces it, between mixes the two (icons' soft edges).
    #[test]
    fn alpha_blits_blend_source_over() {
        assert_eq!(blend_over(0x00FF_0000, 0x0000_00FF), 0x0000_00FF);
        assert_eq!(blend_over(0xFFFF_0000, 0x0000_00FF), 0x00FF_0000);
        assert_eq!(blend_over(0x80FF_FFFF, 0x0000_0000), 0x0080_8080);
        let mut s = Surface::new(2, 1);
        s.buffer.fill(0x0000_0000);
        s.apply(&DrawOp::BlitAlpha { x: 0, y: 0, w: 2, h: 1, argb: vec![0xFFFF_FFFF, 0x80FF_FFFF], hi: None });
        assert_eq!((s.pel(0, 0), s.pel(1, 0)), (Some(0x00FF_FFFF), Some(0x0080_8080)));
        // A short buffer draws nothing.
        s.apply(&DrawOp::BlitAlpha { x: 0, y: 0, w: 2, h: 1, argb: vec![0xFF00_0000], hi: None });
        assert_eq!(s.pel(0, 0), Some(0x00FF_FFFF));
    }

    #[test]
    fn translated_operations_move_their_points_and_patterns() {
        let pat = Pattern { rows: [0x80; 8], fg: 1, bg: 2, origin: (1, 1) };
        let fill = Some(AreaFill { pattern: pat, mix: Mix::Overpaint, back_mix: None });
        let mut ops = vec![
            DrawOp::Box { x1: 0, y1: 1, x2: 2, y2: 3, color: 0, fill: true, mix: Mix::Overpaint },
            DrawOp::Pel { x: 4, y: 5, color: 0, mix: Mix::Overpaint },
            DrawOp::Shape { points: vec![(0, 0), (1, 1)], closed: true, fill, stroke: None },
            DrawOp::Figures { figures: vec![(vec![(2, 2)], true)], rule: None, boundary: 0, fill, stroke: None },
            DrawOp::Blit { hi_src: None, x: 1, y: 1, w: 1, h: 1, src: None, rop: 0, pattern: pat },
            DrawOp::Clear,
        ];
        for op in &mut ops { op.translate(10, 20); }
        assert_eq!(ops[0], DrawOp::Box { x1: 10, y1: 21, x2: 12, y2: 23, color: 0, fill: true, mix: Mix::Overpaint });
        assert_eq!(ops[1], DrawOp::Pel { x: 14, y: 25, color: 0, mix: Mix::Overpaint });
        let moved = Some(AreaFill { pattern: Pattern { origin: (11, 21), ..pat }, mix: Mix::Overpaint, back_mix: None });
        assert_eq!(ops[2], DrawOp::Shape { points: vec![(10, 20), (11, 21)], closed: true, fill: moved, stroke: None });
        assert_eq!(ops[3], DrawOp::Figures { figures: vec![(vec![(12, 22)], true)], rule: None, boundary: 0,
                                              fill: moved, stroke: None });
        assert_eq!(ops[4], DrawOp::Blit { hi_src: None, x: 11, y: 21, w: 1, h: 1, src: None, rop: 0,
                                           pattern: Pattern { origin: (11, 21), ..pat } });
        assert_eq!(ops[5], DrawOp::Clear);
        let mut far = DrawOp::Pel { x: i32::MAX - 1, y: 0, color: 0, mix: Mix::Overpaint };
        far.translate(10, 0);
        assert_eq!(far, DrawOp::Pel { x: i32::MAX, y: 0, color: 0, mix: Mix::Overpaint }, "saturates");
    }

    #[test]
    fn put_span_writes_a_clipped_run_of_pels() {
        const W: u32 = 0x00FF_FFFF; // a blank pel, as row_pels reports it
        let mut s = Surface::new(8, 4);
        s.put_span(2, 1, &[0xFF_11_22_33, 0x00_44_55_66]);
        assert_eq!(s.row_pels(1).unwrap()[1..5], [W, 0x11_22_33, 0x44_55_66, W]);
        // Clipped at both ends, and outside the surface nothing happens.
        s.put_span(-1, 0, &[1, 2, 3]);
        assert_eq!(s.row_pels(0).unwrap()[..3], [2, 3, W]);
        s.put_span(6, 2, &[7, 8, 9]);
        assert_eq!(s.row_pels(2).unwrap()[6..], [7, 8]);
        let generation = s.generation;
        s.put_span(0, 4, &[1]);
        s.put_span(8, 0, &[1]);
        s.put_span(-3, 0, &[1, 2]);
        assert_eq!(s.generation, generation, "nothing written");
    }

    const RED: u32 = 0x00FF_0000;
    const WHITE: u32 = 0x00FF_FFFF;

    fn count(s: &Surface, color: u32) -> usize {
        s.buffer.iter().filter(|&&p| p & RGB_MASK == color).count()
    }

    fn painted_rows(s: &Surface) -> (i32, i32) {
        let rows: Vec<i32> = s.buffer.iter().enumerate()
            .filter(|&(_, &p)| p & RGB_MASK != WHITE)
            .map(|(i, _)| (i as u32 / s.width) as i32).collect();
        (*rows.iter().min().unwrap(), *rows.iter().max().unwrap())
    }

    fn fill(x1: i32, y1: i32, x2: i32, y2: i32, color: u32, mix: Mix) -> DrawOp {
        DrawOp::Box { x1, y1, x2, y2, color, fill: true, mix }
    }

    #[test]
    fn mix_modes_follow_their_raster_operations() {
        let (s, d) = (0x00F0_F00F, 0x00CC_33AA);
        let cases = [
            (FM_OR, s | d), (FM_OVERPAINT, s), (FM_XOR, s ^ d), (FM_LEAVEALONE, d),
            (FM_AND, s & d), (FM_SUBTRACT, !s & d), (FM_MASKSRCNOT, s & !d), (FM_ZERO, 0),
            (FM_NOTMERGESRC, !(s | d)), (FM_NOTXORSRC, !(s ^ d)), (FM_INVERT, !d),
            (FM_MERGESRCNOT, s | !d), (FM_NOTCOPYSRC, !s), (FM_MERGENOTSRC, !s | d),
            (FM_NOTMASKSRC, !(s & d)), (FM_ONE, !0),
        ];
        for (fm, want) in cases {
            assert_eq!(Mix::from_fm(fm).unwrap().apply(s, d), want & RGB_MASK, "FM {fm}");
        }
        assert_eq!(Mix::from_fm(FM_DEFAULT), Some(Mix::Overpaint));
        assert_eq!(Mix::from_fm(3), None, "3 is not a mix mode");
        assert_eq!(Mix::from_fm(18), None, "BM_SRCTRANSPARENT is background-only");
    }

    #[test]
    fn filled_and_outlined_boxes() {
        let mut s = Surface::new(20, 20);
        s.draw(fill(5, 5, 14, 14, RED, Mix::Overpaint));
        assert_eq!(count(&s, RED), 100);
        let mut s = Surface::new(20, 20);
        s.draw(DrawOp::Box { x1: 14, y1: 14, x2: 5, y2: 5, color: RED, fill: false, mix: Mix::Overpaint });
        assert_eq!(count(&s, RED), 36, "corners in either order");
    }

    #[test]
    fn y_runs_upwards_from_the_bottom_row() {
        let mut s = Surface::new(10, 10);
        s.draw(fill(0, 0, 9, 0, RED, Mix::Overpaint));
        assert!(s.buffer[90..100].iter().all(|&p| p == RED), "PM y=0 is the bottom screen row");
        assert_eq!(s.pel(3, 0), Some(RED));
        assert_eq!(s.pel(3, 1), Some(WHITE));
    }

    /// The old renderer clamped coordinates, so a box entirely off the
    /// surface painted its edge; it must draw nothing.
    #[test]
    fn primitives_outside_the_surface_draw_nothing() {
        let mut s = Surface::new(10, 10);
        s.draw(fill(-20, -20, -5, -5, RED, Mix::Overpaint));
        s.draw(fill(30, 2, 40, 4, RED, Mix::Overpaint));
        s.draw(DrawOp::Line { x1: -5, y1: 20, x2: 20, y2: 20, color: RED, mix: Mix::Overpaint, style: SOLID_LINE });
        s.draw(DrawOp::Pel { x: 10, y: 0, color: RED, mix: Mix::Overpaint });
        assert_eq!(count(&s, RED), 0);
        // Partly inside: only the inside part.
        s.draw(fill(-5, -5, 1, 1, RED, Mix::Overpaint));
        assert_eq!(count(&s, RED), 4);
        assert_eq!(s.pel(-1, 0), None);
        assert_eq!(s.pel(0, 10), None);
    }

    /// Guest coordinates at the `i32` limits neither overflow nor take long:
    /// what lies on the surface is drawn, the rest is clipped.
    #[test]
    fn extreme_coordinates_are_clipped_safely() {
        let (lo, hi) = (i32::MIN, i32::MAX);
        let mut s = Surface::new(10, 10);
        let started = std::time::Instant::now();
        for op in [
            fill(lo, lo, hi, hi, RED, Mix::Overpaint),
            DrawOp::Box { x1: lo, y1: lo, x2: hi, y2: hi, color: RED, fill: false, mix: Mix::Xor },
            DrawOp::Line { x1: lo, y1: lo, x2: hi, y2: hi, color: 0, mix: Mix::Overpaint, style: SOLID_LINE },
            DrawOp::Line { x1: hi, y1: 5, x2: lo, y2: 5, color: 0, mix: Mix::Overpaint, style: SOLID_LINE },
            DrawOp::Line { x1: lo, y1: lo, x2: lo, y2: hi, color: 0, mix: Mix::Overpaint, style: SOLID_LINE },
            DrawOp::Pel { x: lo, y: hi, color: 0, mix: Mix::Overpaint },
            DrawOp::Text { x: hi, y: hi, text: "x".into(), color: 0, cjk: CjkRegion::Auto },
            DrawOp::TextFont { x: lo, y: lo, text: "x".into(), color: 0,
                               font: FontSpec::system(), mix: Mix::Xor },
        ] {
            s.draw(op);
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert_eq!(count(&s, RED), 100 - 10 - 9, "fill everywhere, then the horizontal line (y=5) and the diagonal");
        assert_eq!(s.pel(0, 0), Some(0), "the diagonal passes through the corner");
        assert_eq!(s.pel(9, 5), Some(0));
        assert_eq!(s.pel(-1, i32::MIN), None);
    }

    #[test]
    fn surfaces_are_capped_at_the_maximum_size() {
        let s = Surface::new(u32::MAX, 3);
        assert_eq!((s.width, s.height), (MAX_SURFACE_DIM, 3));
        let mut s = Surface::new(2, 2);
        s.resize(5, u32::MAX);
        assert_eq!((s.width, s.height), (5, MAX_SURFACE_DIM));
        assert_eq!(s.buffer.len(), 5 * MAX_SURFACE_DIM as usize);
    }

    #[test]
    fn rop3_matches_the_named_raster_operations() {
        use crate::loader::constants::*;
        let (p, s, d) = (0x00F0_F0F0u32, 0x00CC_CCCC, 0x00AA_AAAA);
        let r = |rop: u32| rop3(rop as u8, p, s, d);
        assert_eq!(r(ROP_SRCCOPY), s);
        assert_eq!(r(ROP_SRCPAINT), s | d);
        assert_eq!(r(ROP_SRCAND), s & d);
        assert_eq!(r(ROP_SRCINVERT), s ^ d);
        assert_eq!(r(ROP_NOTSRCCOPY), !s & RGB_MASK);
        assert_eq!(r(ROP_PATCOPY), p);
        assert_eq!(r(ROP_PATINVERT), p ^ d);
        assert_eq!(r(ROP_DSTINVERT), !d & RGB_MASK);
        assert_eq!(r(ROP_ZERO), 0);
        assert_eq!(r(ROP_ONE), RGB_MASK);
    }

    #[test]
    fn blit_applies_the_rop_inside_the_surface_only() {
        let mut s = Surface::new(4, 4);
        // A 3×2 source, bottom row first, with one hole.
        let src = vec![Some(1), Some(2), None, Some(4), Some(5), Some(6)];
        s.draw(DrawOp::Blit { hi_src: None, x: 2, y: 0, w: 3, h: 2, src: Some(src), rop: 0xCC, pattern: Pattern::solid(0) });
        assert_eq!(s.pel(2, 0), Some(1));
        assert_eq!(s.pel(3, 0), Some(2));
        assert_eq!(s.pel(3, 1), Some(5));
        assert_eq!(s.pel(2, 1), Some(4));
        assert_eq!(s.pel(1, 0), Some(WHITE), "left of the area");
        // No source: pattern copy, and a mismatched source is ignored.
        s.draw(DrawOp::Blit { hi_src: None, x: -1, y: 3, w: 9, h: 9, src: None, rop: 0xF0, pattern: Pattern::solid(RED) });
        assert_eq!(s.row_pels(3), Some(vec![RED; 4]));
        s.draw(DrawOp::Blit { hi_src: None, x: 0, y: 0, w: 2, h: 2, src: Some(vec![Some(7)]), rop: 0xCC, pattern: Pattern::solid(0) });
        assert_eq!(s.pel(0, 0), Some(WHITE));
        // Guest extremes do not overflow.
        s.draw(DrawOp::Blit { hi_src: None, x: i32::MIN, y: i32::MAX, w: u32::MAX, h: 1, src: None, rop: 0xF0, pattern: Pattern::solid(0) });
    }

    #[test]
    fn a_picture_is_drawn_inside_the_surface_only() {
        let mut s = Surface::new(4, 3);
        let draw = |s: &mut Surface, x, y, w, h, n: u32| s.draw(DrawOp::Pels { x, y, w, h, pels: (1..=n).map(|i| 0xFF00_0000 | i).collect() });
        draw(&mut s, 1, 0, 2, 2, 4);
        assert_eq!([s.row_pels(1), s.row_pels(0)], [Some(vec![WHITE, 1, 2, WHITE]), Some(vec![WHITE, 3, 4, WHITE])]);
        draw(&mut s, -1, 1, 6, 4, 24);
        assert_eq!([s.row_pels(2), s.row_pels(1), s.row_pels(0)], [Some(vec![14, 15, 16, 17]), Some(vec![20, 21, 22, 23]), Some(vec![WHITE, 3, 4, WHITE])]);
        let before = s.buffer.clone();
        for (x, y, w, h, n) in [(4, 0, 2, 2, 4), (-2, 0, 2, 2, 4), (0, 3, 2, 2, 4), (0, -2, 2, 2, 4), (0, 0, 2, 2, 3), (i32::MIN, i32::MAX, 1, 1, 1), (i32::MAX, i32::MIN, 1, 1, 1)] {
            draw(&mut s, x, y, w, h, n);
            assert!(s.buffer == before, "{x},{y}");
        }
    }

    #[test]
    fn line_styles_skip_pels() {
        let mut s = Surface::new(16, 1);
        s.draw(DrawOp::Line { x1: 0, y1: 0, x2: 15, y2: 0, color: RED, mix: Mix::Overpaint, style: 0xAAAA });
        assert_eq!(count(&s, RED), 8);
        assert_eq!(s.pel(0, 0), Some(RED));
        assert_eq!(s.pel(1, 0), Some(WHITE));
    }

    #[test]
    fn rows_can_be_written_and_read() {
        let mut s = Surface::new(3, 2);
        s.put_row(1, &[1, 2, 3, 4]);
        assert_eq!(s.row_pels(1), Some(vec![1, 2, 3]));
        assert_eq!(s.pel(0, 1), Some(1));
        assert_eq!(s.row_pels(2), None);
        s.put_row(-1, &[9]);
    }

    #[test]
    fn lines_include_both_end_points() {
        for (x1, y1, x2, y2, n) in [(0, 5, 19, 5, 20), (5, 0, 5, 9, 10), (0, 0, 9, 9, 10), (9, 9, 0, 0, 10)] {
            let mut s = Surface::new(20, 10);
            s.draw(DrawOp::Line { x1, y1, x2, y2, color: RED, mix: Mix::Overpaint, style: SOLID_LINE });
            assert_eq!(count(&s, RED), n, "line {x1},{y1} → {x2},{y2}");
            assert_eq!(s.pel(x1, y1), Some(RED));
            assert_eq!(s.pel(x2, y2), Some(RED));
        }
    }

    /// XOR drawing twice restores the original pixels: outline corners and
    /// line pels are touched exactly once each.
    #[test]
    fn xor_twice_restores_the_surface() {
        let mut s = Surface::new(30, 30);
        s.draw(fill(0, 0, 29, 29, 0x0012_3456, Mix::Overpaint));
        let before = s.buffer.clone();
        let ops = [
            fill(2, 2, 20, 10, 0x00FF_00FF, Mix::Xor),
            DrawOp::Box { x1: 5, y1: 5, x2: 25, y2: 25, color: 0x0000_FFFF, fill: false, mix: Mix::Xor },
            DrawOp::Box { x1: 7, y1: 7, x2: 7, y2: 20, color: 0x0000_FFFF, fill: false, mix: Mix::Xor },
            DrawOp::Line { x1: 0, y1: 29, x2: 29, y2: 3, color: 0x00FF_FFFF, mix: Mix::Xor, style: SOLID_LINE },
            DrawOp::Pel { x: 4, y: 4, color: 0x0080_8080, mix: Mix::Xor },
            DrawOp::TextFont { x: 2, y: 12, text: "XOR".into(), color: 0x00FF_FFFF,
                               font: FontSpec::system(), mix: Mix::Xor },
        ];
        for op in ops.iter().chain(ops.iter()) {
            s.draw(op.clone());
        }
        assert_eq!(s.buffer.iter().map(|p| p & RGB_MASK).collect::<Vec<_>>(),
                   before.iter().map(|p| p & RGB_MASK).collect::<Vec<_>>());
    }

    #[test]
    fn invert_and_leave_alone_ignore_the_colour() {
        let mut s = Surface::new(4, 4);
        s.draw(fill(0, 0, 3, 3, 0x0010_2030, Mix::Overpaint));
        s.draw(fill(0, 0, 1, 1, RED, Mix::Invert));
        s.draw(fill(2, 2, 3, 3, RED, Mix::LeaveAlone));
        assert_eq!(s.pel(0, 0), Some(0x00EF_DFCF));
        assert_eq!(s.pel(3, 3), Some(0x0010_2030));
    }

    /// A smooth disc is solid inside, partly covered at its edge and
    /// untouched outside; the compositor's buffer form keeps the top byte.
    #[test]
    fn smooth_shapes_blend_by_coverage() {
        let mut s = Surface::new(20, 20);
        s.draw(DrawOp::Box { x1: 0, y1: 0, x2: 19, y2: 19, color: 0x00FF_FFFF, fill: true, mix: Mix::Overpaint });
        s.draw(DrawOp::Smooth { shape: SmoothShape::Disc { cx: 10.0, cy: 10.0, r: 6.0 }, color: 0 });
        let px = |x: i32, y: i32| s.buffer[s.index(x, y).unwrap()];
        assert_eq!(px(10, 10), 0, "inside");
        assert_eq!(px(1, 1), 0x00FF_FFFF, "outside");
        let edge = px(15, 12);
        assert!(edge != 0 && edge != 0x00FF_FFFF && edge & 0xFF == edge >> 16 & 0xFF, "a grey edge: {edge:06X}");
        let mut buf = vec![0xFF00_0000u32; 16];
        smooth_into(&mut buf, 4, &SmoothShape::Polygon(vec![(0.0, 0.0), (4.0, 0.0), (0.0, 4.0)]), 0x00FF_FFFF);
        assert_eq!(buf[0], 0xFFFF_FFFF, "covered, top byte kept");
        assert_eq!(buf[15], 0xFF00_0000, "outside the triangle");
    }

    #[test]
    fn text_is_anti_aliased_only_when_overpainting() {
        let mut s = Surface::new(40, 30);
        s.draw(DrawOp::TextFont { x: 2, y: 8, text: "Wg".into(), color: 0,
                                  font: FontSpec::system(), mix: Mix::Overpaint });
        let shades = s.buffer.iter().filter(|&&p| p & RGB_MASK != 0 && p & RGB_MASK != WHITE).count();
        assert!(shades > 0, "overpainted text is blended");
        let mut s = Surface::new(40, 30);
        s.draw(DrawOp::TextFont { x: 2, y: 8, text: "Wg".into(), color: WHITE,
                                  font: FontSpec::system(), mix: Mix::Xor });
        assert!(s.buffer.iter().all(|&p| p & RGB_MASK == 0 || p & RGB_MASK == WHITE),
                "mixed text has whole pels only");
        assert!(count(&s, 0) > 0);
    }

    /// `Text` places the 16-px line box with its bottom at `y`; `TextFont`
    /// places the baseline there.
    #[test]
    fn text_line_box_and_baseline_placement() {
        let (w, h) = (32u32, 64u32);
        let y = 20;
        let mut s = Surface::new(w, h);
        s.draw(DrawOp::Text { x: 0, y, text: "Tg".into(), color: 0, cjk: CjkRegion::Auto });
        let (top, bot) = painted_rows(&s);
        assert!(top >= h as i32 - y - 16 && bot < h as i32 - y, "top={top} bot={bot}");

        let text_font = |text: &str| {
            let mut s = Surface::new(w, h);
            s.draw(DrawOp::TextFont { x: 0, y, text: text.into(), color: 0,
                                      font: FontSpec::system(), mix: Mix::Overpaint });
            painted_rows(&s)
        };
        // A capital rests on PM row `y`, i.e. screen row h - 1 - y…
        assert_eq!(text_font("T").1, h as i32 - 1 - y);
        // …while a descender reaches below it.
        assert!(text_font("g").1 > h as i32 - 1 - y);
        // And the text is right side up: the bar of a T is above its stem.
        let mut s = Surface::new(16, 32);
        s.draw(DrawOp::TextFont { x: 0, y: 8, text: "T".into(), color: 0,
                                  font: FontSpec::system(), mix: Mix::Overpaint });
        let (top, bot) = painted_rows(&s);
        let dark = |row: i32| (0..16).filter(|&x| s.buffer[(row * 16 + x) as usize] & 0xFF < 0x80).count();
        assert!(dark(top) > dark((top + bot) / 2));
    }

    #[test]
    fn clear_blanks_the_surface() {
        let mut s = Surface::new(5, 5);
        s.draw(fill(0, 0, 4, 4, RED, Mix::Overpaint));
        s.draw(DrawOp::Clear);
        assert!(s.buffer.iter().all(|&p| p == SURFACE_BLANK));
    }

    /// A surface whose pixel at (column c, row r from the top) is `100 * r + c`.
    fn numbered(w: u32, h: u32) -> Surface {
        let mut s = Surface::new(w, h);
        for (i, p) in s.buffer.iter_mut().enumerate() {
            *p = (100 * (i / w as usize) + i % w as usize) as u32;
        }
        s
    }

    #[test]
    fn resize_keeps_the_bottom_left_content() {
        // Grow 3×2 → 4×3: the old rows end up at the bottom, left-aligned.
        let mut s = numbered(3, 2);
        s.resize(4, 3);
        let b = SURFACE_BLANK;
        assert_eq!((s.width, s.height), (4, 3));
        assert_eq!(s.buffer, vec![b, b, b, b,
                                  0, 1, 2, b,
                                  100, 101, 102, b]);
        // Shrink 3×3 → 2×2: the bottom-left 2×2 survives.
        let mut s = numbered(3, 3);
        s.resize(2, 2);
        assert_eq!(s.buffer, vec![100, 101, 200, 201]);
        // Same size: untouched.
        let mut s = numbered(2, 2);
        s.resize(2, 2);
        assert_eq!(s.buffer, numbered(2, 2).buffer);
    }

    #[test]
    fn recording_keeps_the_applied_operations() {
        let mut s = Surface::new(4, 4);
        s.draw(DrawOp::Clear);
        s.record = Some(Vec::new());
        s.draw(DrawOp::Pel { x: 1, y: 1, color: RED, mix: Mix::Overpaint });
        assert_eq!(s.record.as_deref(), Some(&[DrawOp::Pel { x: 1, y: 1, color: RED, mix: Mix::Overpaint }][..]));
    }

    #[test]
    fn generation_changes_with_pixels_and_size_only() {
        let mut s = Surface::new(4, 4);
        let g0 = s.generation();
        s.draw(DrawOp::Pel { x: 1, y: 1, color: RED, mix: Mix::Overpaint });
        let g1 = s.generation();
        assert_ne!(g1, g0, "drawing changes it");
        let _ = (s.pel(1, 1), s.row_pels(1));
        assert_eq!(s.generation(), g1, "reading does not");
        s.put_row(0, &[RED]);
        let g2 = s.generation();
        assert_ne!(g2, g1, "put_row changes it");
        s.put_row(99, &[RED]);
        assert_eq!(s.generation(), g2, "a row outside the surface does not");
        s.resize(4, 4);
        assert_eq!(s.generation(), g2, "resizing to the same size does not");
        s.resize(5, 4);
        assert_ne!(s.generation(), g2, "a real resize does");
    }

    /// Every pel an operation changes lies inside what `take_changes`
    /// reports, and the report starts afresh after each call.
    #[test]
    fn changes_cover_every_changed_pel() {
        let ops = vec![
            DrawOp::Box { x1: 3, y1: 4, x2: 20, y2: 9, color: RED, fill: true, mix: Mix::Overpaint },
            DrawOp::Box { x1: 30, y1: 20, x2: 2, y2: 28, color: RED, fill: false, mix: Mix::Xor },
            DrawOp::Line { x1: -50, y1: 3, x2: 70, y2: 37, color: RED, mix: Mix::Overpaint, style: SOLID_LINE },
            DrawOp::Line { x1: 5, y1: 30, x2: 5, y2: 2, color: RED, mix: Mix::Invert, style: SOLID_LINE },
            DrawOp::Text { x: 2, y: 10, text: "Hég".into(), color: RED, cjk: CjkRegion::Auto },
            DrawOp::TextFont { x: 30, y: 25, text: "Åy".into(), color: RED, font: FontSpec::system(), mix: Mix::Overpaint },
            DrawOp::Pel { x: 63, y: 0, color: RED, mix: Mix::Overpaint },
            DrawOp::Pel { x: 64, y: 0, color: RED, mix: Mix::Overpaint },
            DrawOp::Blit { hi_src: None, x: 50, y: 30, w: 30, h: 30, src: None, rop: 0x55, pattern: Pattern::solid(0) },
            DrawOp::Blit { hi_src: None, x: i32::MIN, y: i32::MAX, w: u32::MAX, h: 3, src: None, rop: 0xFF, pattern: Pattern::solid(0) },
        ];
        for op in ops {
            let mut s = Surface::new(64, 40);
            for (i, p) in s.buffer.iter_mut().enumerate() { *p = (i as u32).wrapping_mul(2654435761) & RGB_MASK; }
            let before = s.buffer.clone();
            s.take_changes();
            s.draw(op.clone());
            let changed = s.take_changes();
            for (i, (a, b)) in before.iter().zip(&s.buffer).enumerate() {
                if a != b {
                    let (x, y) = ((i % 64) as i32, (i / 64) as i32);
                    assert!(covered(&changed, Rect::at(x, y, 1, 1)), "{op:?}: ({x}, {y}) outside {changed:?}");
                }
            }
            assert!(changed.iter().all(|r| Rect::at(0, 0, 64, 40).contains(r)), "{op:?}: {changed:?} is clipped");
            assert!(s.take_changes().is_empty(), "taken");
        }
        let mut s = Surface::new(8, 8);
        s.put_row(2, &[RED]);
        assert_eq!(s.take_changes(), [Rect::at(0, 5, 8, 1)], "PM row 2 is screen row 5");
        s.resize(9, 8);
        assert_eq!(s.take_changes(), [Rect::at(0, 0, 9, 8)], "a resize changes everything");
        s.draw(DrawOp::Pel { x: 1, y: 1, color: RED, mix: Mix::Overpaint });
        s.draw(DrawOp::Pel { x: 2, y: 2, color: RED, mix: Mix::Overpaint });
        assert_eq!(s.take_changes(), [Rect::new(1, 5, 3, 7)], "touching changes merge");
    }

    /// Whether `r` lies inside one of `rects`.
    fn covered(rects: &[Rect], r: Rect) -> bool { rects.iter().any(|c| c.contains(&r)) }

    /// Changes far apart stay apart, so a compositor copies only them;
    /// past `MAX_DAMAGE_RECTS` they collapse into their bounding box.
    #[test]
    fn changes_far_apart_stay_apart() {
        let mut s = Surface::new(100, 100);
        s.take_changes();
        s.draw(DrawOp::Pel { x: 1, y: 1, color: RED, mix: Mix::Overpaint });
        s.draw(DrawOp::Pel { x: 90, y: 90, color: RED, mix: Mix::Overpaint });
        assert_eq!(s.take_changes(), [Rect::at(1, 98, 1, 1), Rect::at(90, 9, 1, 1)], "a corner each, not the window");
        for i in 0..=crate::gui::damage::MAX_DAMAGE_RECTS as i32 {
            s.draw(DrawOp::Pel { x: i * 10, y: 0, color: RED, mix: Mix::Overpaint });
        }
        assert_eq!(s.take_changes(), [Rect::new(0, 99, 81, 100)], "too many: their bounding box");
    }

    #[test]
    fn scroll_moves_pels_and_records_the_change() {
        let mut s = numbered(16, 12);
        let before = s.buffer.clone();
        let at = |p: &[u32], x: i32, y: i32| p[((11 - y) * 16 + x) as usize];
        s.take_changes();
        let g = s.generation();
        // Up 2 and left 3 over the overlapping area x 2..10, y 4..9.
        s.scroll(2, 4, 10, 9, -3, 2);
        for y in 0..12 {
            for x in 0..16 {
                let want = if (2..10).contains(&x) && (4..9).contains(&y) {
                    at(&before, x + 3, y - 2)
                } else {
                    at(&before, x, y)
                };
                assert_eq!(s.pel(x, y), Some(want), "({x}, {y})");
            }
        }
        assert!(s.generation() > g);
        assert_eq!(s.take_changes(), [Rect::new(2, 3, 10, 8)], "PM rows 4..9 are screen rows 3..8");
        // Sources off the surface leave the destination; the destination is clipped.
        let mut s = numbered(4, 4);
        let before = s.buffer.clone();
        s.scroll(-10, -10, 100, 100, 3, 0);
        assert_eq!(s.pel(3, 0), Some(at4(&before, 0, 0)));
        assert_eq!(s.pel(2, 0), Some(at4(&before, 2, 0)), "source off the surface");
        s.scroll(0, 0, 4, 4, i32::MIN, i32::MAX);
        s.scroll(5, 5, 9, 9, 1, 1);
    }

    fn at4(p: &[u32], x: i32, y: i32) -> u32 {
        p[((3 - y) * 4 + x) as usize]
    }

    fn rect_points(x1: i32, y1: i32, x2: i32, y2: i32) -> Vec<(i32, i32)> {
        vec![(x1, y1), (x2, y1), (x2, y2), (x1, y2)]
    }

    fn solid_fill(color: u32, mix: Mix) -> Option<AreaFill> {
        Some(AreaFill { pattern: Pattern::solid(color), mix, back_mix: None })
    }

    fn stroke(color: u32, width: u32) -> Option<Stroke> {
        Some(Stroke { color, mix: Mix::Overpaint, style: SOLID_LINE, width })
    }

    #[test]
    fn closed_rectangles_cover_the_same_pels_as_boxes() {
        for (fill, outline) in [(true, false), (false, true)] {
            let mut a = Surface::new(40, 30);
            a.draw(DrawOp::Box { x1: 3, y1: 4, x2: 20, y2: 15, color: RED, fill, mix: Mix::Overpaint });
            let mut b = Surface::new(40, 30);
            b.draw(DrawOp::Shape {
                points: rect_points(3, 4, 20, 15), closed: true,
                fill: if fill { solid_fill(RED, Mix::Overpaint) } else { None },
                stroke: if outline { stroke(RED, 1) } else { None },
            });
            assert_eq!(a.buffer, b.buffer, "fill {fill}, outline {outline}");
        }
    }

    #[test]
    fn shapes_paint_each_pel_once() {
        let mut s = Surface::new(40, 30);
        for (i, p) in s.buffer.iter_mut().enumerate() { *p = (i as u32).wrapping_mul(2654435761) & RGB_MASK; }
        let before = s.buffer.clone();
        let op = DrawOp::Shape {
            points: vec![(5, 5), (30, 8), (18, 25)], closed: true,
            fill: solid_fill(0x00_FF00FF, Mix::Xor),
            stroke: Some(Stroke { color: 0x00_00FFFF, mix: Mix::Xor, style: SOLID_LINE, width: 3 }),
        };
        s.draw(op.clone());
        assert_ne!(s.buffer, before);
        s.draw(op);
        assert_eq!(s.buffer, before, "XOR twice restores every pel");
    }

    #[test]
    fn pattern_fills_leave_or_paint_the_clear_pels() {
        let checker = Pattern { rows: [0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55],
                                fg: RED, bg: 0x00_0000FF, origin: (0, 0) };
        for back_mix in [None, Some(Mix::Overpaint)] {
            let mut s = Surface::new(16, 16);
            s.draw(DrawOp::Shape { points: rect_points(0, 0, 15, 15), closed: true,
                                   fill: Some(AreaFill { pattern: checker, mix: Mix::Overpaint, back_mix }),
                                   stroke: None });
            assert_eq!(s.pel(0, 0), Some(RED), "row 0 starts with a set bit");
            assert_eq!(s.pel(1, 1), Some(RED), "row 1 = 0x55");
            let clear = if back_mix.is_some() { 0x00_0000FF } else { SURFACE_BLANK & RGB_MASK };
            assert_eq!(s.pel(1, 0), Some(clear), "clear bit with back mix {back_mix:?}");
            assert_eq!(s.pel(9, 8), Some(clear), "the pattern repeats every 8 pels");
        }
        // The origin shifts the pattern.
        let shifted = Pattern { origin: (1, 0), ..checker };
        assert!(shifted.bit(1, 0) && !shifted.bit(0, 0) && shifted.bit(-1, 0));
        assert!(Pattern::solid(RED).is_solid() && !checker.is_solid());
    }

    #[test]
    fn wide_strokes_are_centred_on_the_path() {
        let mut s = Surface::new(30, 20);
        s.draw(DrawOp::Shape { points: vec![(5, 10), (20, 10)], closed: false, fill: None, stroke: stroke(RED, 3) });
        for y in 9..=11 { assert_eq!(s.pel(12, y), Some(RED), "row {y} inside the 3-pel width"); }
        assert_ne!(s.pel(12, 8), Some(RED));
        assert_ne!(s.pel(12, 12), Some(RED));
        assert_eq!(s.pel(4, 10), Some(RED), "the brush reaches past the end point");
        // Width 2 covers the path and one pel on one side.
        let mut s = Surface::new(30, 20);
        s.draw(DrawOp::Shape { points: vec![(5, 10), (20, 10)], closed: false, fill: None, stroke: stroke(RED, 2) });
        let rows: Vec<i32> = (5..15).filter(|&y| s.pel(12, y) == Some(RED)).collect();
        assert_eq!(rows.len(), 2);
        assert!(rows.contains(&10));
    }

    #[test]
    fn line_styles_run_on_across_shape_segments() {
        let mut s = Surface::new(40, 10);
        // 0xF0F0: 4 on, 4 off. A corner at x = 6 sits inside an "on" run.
        let dashed = Some(Stroke { color: RED, mix: Mix::Overpaint, style: 0xF0F0, width: 1 });
        s.draw(DrawOp::Shape { points: vec![(0, 5), (6, 5), (13, 5)], closed: false, fill: None, stroke: dashed });
        let on: Vec<i32> = (0..14).filter(|&x| s.pel(x, 5) == Some(RED)).collect();
        assert_eq!(on, vec![0, 1, 2, 3, 8, 9, 10, 11], "one continuous dash pattern");
    }

    /// A shape whose first segment lies wholly outside the surface: that
    /// segment walks no pel. Giving one back anyway wrapped the style count,
    /// and the next pel overflowed it, a panic that ended the desktop server
    /// (an ellipse's outline after its window was made smaller).
    #[test]
    fn a_segment_wholly_outside_the_surface_keeps_the_style_count() {
        let mut s = Surface::new(40, 10);
        let dashed = Some(Stroke { color: RED, mix: Mix::Overpaint, style: 0xF0F0, width: 1 });
        s.draw(DrawOp::Shape { points: vec![(-500, -500), (-400, -500), (0, 5), (13, 5)], closed: false,
                               fill: None, stroke: dashed });
        assert!((0..14).any(|x| s.pel(x, 5) == Some(RED)), "the visible segment is drawn");
        s.draw(DrawOp::Shape { points: vec![(-500, -500), (-400, -500), (-300, -500), (5, 5), (20, 5)],
                               closed: true, fill: solid_fill(RED, Mix::Overpaint), stroke: stroke(RED, 1) });
    }

    #[test]
    fn shapes_with_extreme_coordinates_are_safe() {
        let mut s = Surface::new(20, 20);
        s.draw(DrawOp::Shape { points: vec![(i32::MIN, i32::MIN), (i32::MAX, 0), (0, i32::MAX)], closed: true,
                               fill: solid_fill(RED, Mix::Overpaint),
                               stroke: Some(Stroke { color: RED, mix: Mix::Xor, style: SOLID_LINE, width: u32::MAX }) });
        s.draw(DrawOp::Shape { points: Vec::new(), closed: true, fill: solid_fill(RED, Mix::Overpaint), stroke: None });
        s.draw(DrawOp::Shape { points: vec![(5, 5)], closed: false, fill: None, stroke: stroke(RED, 1) });
        assert_eq!(s.pel(5, 5), Some(RED), "a one-point path draws its point");
        let many: Vec<(i32, i32)> = (0..MAX_SHAPE_POINTS as i32 * 2).map(|i| (i % 20, i % 7)).collect();
        s.draw(DrawOp::Shape { points: many, closed: true, fill: solid_fill(RED, Mix::Xor), stroke: None });
    }

    #[test]
    fn shape_changes_are_tracked() {
        let mut s = Surface::new(64, 40);
        s.take_changes();
        let before = s.buffer.clone();
        s.draw(DrawOp::Shape { points: vec![(-10, 3), (70, 30), (20, 45)], closed: true,
                               fill: solid_fill(RED, Mix::Overpaint), stroke: stroke(RED, 5) });
        let changed = s.take_changes();
        for (i, (a, b)) in before.iter().zip(&s.buffer).enumerate() {
            if a != b {
                assert!(covered(&changed, Rect::at((i % 64) as i32, (i / 64) as i32, 1, 1)));
            }
        }
    }

    #[test]
    fn clipped_drawing_keeps_only_the_region() {
        use crate::gui::region::{RRect, Region};
        let clip = Region::from_rects(&[RRect::new(2, 2, 6, 6), RRect::new(10, 0, 12, 20)]).unwrap();
        let mut s = Surface::new(20, 20);
        s.draw_clipped(fill(0, 0, 19, 19, RED, Mix::Overpaint), Some(&clip));
        assert_eq!(count(&s, RED), 16 + 40);
        assert_eq!(s.pel(2, 2), Some(RED));
        assert_eq!(s.pel(6, 2), Some(WHITE), "right edge of the clip is out");
        assert_eq!(s.pel(11, 19), Some(RED));
        // Mixes: pels outside are left exactly as they were.
        s.draw_clipped(fill(0, 0, 19, 19, RED, Mix::Xor), Some(&clip));
        assert_eq!(count(&s, RED), 0);
        assert_eq!(count(&s, 0), 56, "RED XOR RED");
        // Text and lines clip too; no clip at all draws everything.
        let mut t = Surface::new(20, 20);
        t.draw_clipped(DrawOp::Line { x1: 0, y1: 4, x2: 19, y2: 4, color: RED, mix: Mix::Overpaint, style: SOLID_LINE },
                       Some(&clip));
        assert_eq!(count(&t, RED), 4 + 2);
        t.draw_clipped(fill(0, 0, 19, 19, RED, Mix::Overpaint), None);
        assert_eq!(count(&t, RED), 400);
        // A clip that misses the operation draws nothing.
        let far = Region::rect(RRect::new(100, 100, 120, 120));
        let mut u = Surface::new(20, 20);
        u.draw_clipped(fill(0, 0, 19, 19, RED, Mix::Overpaint), Some(&far));
        assert_eq!(count(&u, RED), 0);
    }

    #[test]
    fn figures_fill_by_rule_with_or_without_edges() {
        let square = |x0: i32, y0: i32, x1: i32, y1: i32| (vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)], true);
        let solid = Some(AreaFill { pattern: Pattern::solid(RED), mix: Mix::Overpaint, back_mix: None });
        let figs = vec![square(0, 0, 9, 9), square(5, 5, 14, 14)];
        let mut alt = Surface::new(20, 20);
        alt.draw(DrawOp::Figures { figures: figs.clone(), rule: Some(FillRule::Alternate), boundary: 1,
                                   fill: solid, stroke: None });
        assert_eq!(alt.pel(7, 7), Some(WHITE), "overlap outside");
        assert_eq!(alt.pel(2, 2), Some(RED));
        let mut wind = Surface::new(20, 20);
        wind.draw(DrawOp::Figures { figures: figs, rule: Some(FillRule::Winding), boundary: 1,
                                    fill: solid, stroke: None });
        assert_eq!(wind.pel(7, 7), Some(RED), "overlap inside");
        // Exclusive: no bottom and right edges.
        let mut ex = Surface::new(20, 20);
        ex.draw(DrawOp::Figures { figures: vec![square(0, 0, 9, 9)], rule: Some(FillRule::Alternate),
                                  boundary: 0, fill: solid, stroke: None });
        assert_eq!(count(&ex, RED), 81);
        assert_eq!(ex.pel(0, 9), Some(RED));
        assert_eq!(ex.pel(9, 5), Some(WHITE));
        assert_eq!(ex.pel(5, 0), Some(WHITE));
        // A wide boundary without an inside (a stroked path).
        let mut st = Surface::new(20, 20);
        st.draw(DrawOp::Figures { figures: vec![(vec![(2, 10), (17, 10)], false)], rule: None,
                                  boundary: 3, fill: solid, stroke: None });
        assert_eq!(count(&st, RED), 18 * 3, "square brush: one pel past each end");
        // The boundary brush is bounded.
        let mut big = Surface::new(20, 20);
        big.draw(DrawOp::Figures { figures: vec![(vec![(10, 10)], false)], rule: None,
                                   boundary: u32::MAX, fill: solid, stroke: None });
        assert_eq!(count(&big, RED), 400, "64 pels wide covers all");
    }
}
