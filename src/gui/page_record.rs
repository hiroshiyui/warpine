// SPDX-License-Identifier: GPL-3.0-or-later

//! What is drawn on a printer's page, kept beside its pels (ADR-0239).
//!
//! A page's [`Surface`](super::surface::Surface) tells its [`PageRecord`] of
//! every drawing operation before it is applied. Text, lines and figures
//! drawn over what is there become items of their own; anything else (a mix,
//! a pattern, a blit, pels written directly) becomes a picture of the pels it
//! changed, taken before the next item that is not one: as items are painted
//! in order, a picture is right whatever made its pels.
//!
//! Coordinates are PM's: pels, y up from the page's bottom, pel `(x, y)`
//! covering `[x, x+1) × [y, y+1)`.

use super::damage::Rect;
use super::font::{self, FontSpec, GlyphFace};
use super::glyph_transform::{self, Matrix};
use super::region::{FillRule, RRect, RectOrder, Region};
use super::surface::{AreaFill, DrawOp, Mix, Stroke, Surface, MAX_BOUNDARY_WIDTH, MAX_RUN_GLYPHS, MAX_STROKE_WIDTH, SOLID_LINE};

/// The bytes of items a page holds; what is drawn past them becomes one
/// picture (Warpine's bound).
const MAX_RECORD_BYTES: usize = 8 << 20;
/// The rectangles of a clip region an item is clipped by; an operation
/// clipped by more becomes a picture.
const MAX_CLIP_RECTS: usize = 64;
/// How hard pictures are compressed (zlib's level).
const COMPRESSION: u8 = 6;
/// The pages' worth of pels a page's pictures are made of; what is drawn
/// past them becomes one picture (Warpine's bound, for the time it takes to
/// compress them).
const MAX_PICTURED_PAGES: u64 = 32;
/// Pels: a figure with a point this far from the page is a picture. (The
/// file's numbers stay exact, and no reader follows a dashed line that
/// long.)
const FAR: i32 = 1 << 16;
/// Pels: points this near are one place.
const NEAR: f32 = 0.01;
const RGB_MASK: u32 = 0x00FF_FFFF;

/// A character at its place: its origin on its baseline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedGlyph {
    pub ch: char,
    pub face: GlyphFace,
    /// The face's em, in pels.
    pub size: f32,
    pub x: f32,
    pub y: f32,
}

/// A line's look: its width in pels and its 16-pel style
/// ([`SOLID_LINE`]: solid), measured along the line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageStroke {
    pub color: u32,
    pub width: f32,
    pub style: u16,
}

/// A list of points, and whether its outline goes back to its start.
pub type Figure = (Vec<(f32, f32)>, bool);

#[derive(Clone, Debug, PartialEq)]
pub enum PageDrawing {
    Rect { x: f32, y: f32, w: f32, h: f32, color: u32 },
    /// The inside of all figures together by the rule, then their outlines.
    Path { figures: Vec<Figure>, fill: Option<(u32, FillRule)>, stroke: Option<PageStroke> },
    /// Characters, their shapes mapped by `matrix`.
    Text { glyphs: Vec<PlacedGlyph>, matrix: Matrix, color: u32 },
    /// A picture of `w × h` pels with its lower left corner at `(x, y)`:
    /// RGB rows, top first, as zlib data.
    Picture { x: i32, y: i32, w: u32, h: u32, zlib_rgb: Vec<u8> },
}

/// One thing on the page, inside the rectangles of `clip` where there are
/// any.
#[derive(Clone, Debug, PartialEq)]
pub struct PageItem {
    pub drawing: PageDrawing,
    pub clip: Vec<RRect>,
}

impl PageItem {
    /// The bytes the item takes, roughly those in a file too.
    fn bytes(&self) -> usize {
        size_of::<PageItem>() + self.clip.len() * size_of::<RRect>() + match &self.drawing {
            PageDrawing::Rect { .. } => 0,
            PageDrawing::Path { figures, .. } => figures.iter().map(|(p, _)| size_of::<Figure>() + p.len() * size_of::<(f32, f32)>()).sum(),
            PageDrawing::Text { glyphs, .. } => glyphs.len() * size_of::<PlacedGlyph>(),
            PageDrawing::Picture { zlib_rgb, .. } => zlib_rgb.len(),
        }
    }
}

/// How the operation being drawn is clipped.
#[derive(Clone, Debug, Default, PartialEq)]
enum Clip {
    #[default]
    None,
    By(Vec<RRect>),
    /// By more rectangles than an item is given.
    Finely,
}

/// The items of a page so far.
#[derive(Clone, Debug, Default)]
pub struct PageRecord {
    items: Vec<PageItem>,
    bytes: usize,
    /// Pels changed by what is no item yet (rows from the top).
    pending: Option<Rect>,
    /// Pels that went into pictures so far.
    pictured: u64,
    clip: Clip,
}

/// What an operation is on a page.
enum Said {
    Nothing,
    /// The whole page in one colour: what was there is gone.
    Cover(u32),
    Drawings(Vec<PageDrawing>),
    /// Only its pels say it.
    Pels,
}

fn area(r: Rect) -> i64 { i64::from(r.width()) * i64::from(r.height()) }

fn union(a: Rect, b: Rect) -> Rect {
    Rect::new(a.x0.min(b.x0), a.y0.min(b.y0), a.x1.max(b.x1), a.y1.max(b.y1))
}

impl PageRecord {
    /// The bytes the items hold together.
    pub fn bytes(&self) -> usize { self.bytes }

    /// The items; [`Self::settle`] first, or the last pictures are missing.
    pub fn into_items(self) -> Vec<PageItem> { self.items }

    fn full(&self, surface: &Surface) -> bool {
        self.bytes >= MAX_RECORD_BYTES || self.pictured >= MAX_PICTURED_PAGES * area(surface.bounds()) as u64
    }

    /// Nothing but one picture of the page as it is: less to hold than many
    /// items, whose text is lost.
    pub fn flatten(&mut self, surface: &Surface) {
        *self = PageRecord { pending: Some(surface.bounds()), clip: std::mem::take(&mut self.clip), ..PageRecord::default() };
        self.settle(surface);
    }

    /// Whether the clip leaves nothing of `touched` (rows from the top).
    fn clipped_away(&self, touched: Rect, surface: &Surface) -> bool {
        let height = surface.height as i32;
        matches!(&self.clip, Clip::By(rects) if !rects.iter().any(|r|
            r.x0 < touched.x1 && touched.x0 < r.x1 && r.y0 < height - touched.y0 && height - touched.y1 < r.y1))
    }

    /// The clip of the operations that follow; `None`: none.
    pub fn set_clip(&mut self, clip: Option<&Region>) {
        self.clip = match clip {
            None => Clip::None,
            Some(r) if r.rect_count() > MAX_CLIP_RECTS => Clip::Finely,
            Some(r) => Clip::By(r.rects(RectOrder::LeftRightTopBottom)),
        };
    }

    /// Take note of `op`, which `surface` is about to apply to the pels
    /// `touched` (rows from the top).
    pub fn note(&mut self, op: &DrawOp, touched: Rect, surface: &Surface) {
        let mut touched = touched.intersect(&surface.bounds());
        // What a text touches is given as whole rows.
        if let Some((x0, x1)) = text_columns(op) { (touched.x0, touched.x1) = (touched.x0.max(x0), touched.x1.min(x1)); }
        if touched.is_empty() || self.clipped_away(touched, surface) { return; }
        if self.clip == Clip::Finely { return self.note_pels(touched, surface); }
        match said(op, surface) {
            Said::Nothing => {}
            Said::Cover(color) if self.clip == Clip::None => {
                *self = PageRecord { pictured: self.pictured, ..PageRecord::default() };
                if color & RGB_MASK != RGB_MASK {
                    self.push(PageDrawing::Rect { x: 0.0, y: 0.0, w: surface.width as f32, h: surface.height as f32, color });
                }
            }
            _ if self.full(surface) => self.note_pels(touched, surface),
            Said::Cover(color) => {
                self.settle(surface);
                self.push(PageDrawing::Rect { x: 0.0, y: 0.0, w: surface.width as f32, h: surface.height as f32, color });
            }
            Said::Drawings(drawings) => {
                self.settle(surface);
                for d in drawings { self.push(d); }
            }
            Said::Pels => self.note_pels(touched, surface),
        }
    }

    /// Take note that the pels `r` (rows from the top) were or are about to
    /// be written other than by an item. Pels beside or over the pending
    /// ones join them.
    pub fn note_pels(&mut self, r: Rect, surface: &Surface) {
        let r = r.intersect(&surface.bounds());
        if r.is_empty() { return; }
        self.pending = Some(match self.pending {
            None => r,
            Some(p) => {
                let both = union(p, r);
                if self.full(surface) || area(both) <= area(p) + area(r) { both } else { self.settle(surface); r }
            }
        });
    }

    /// Make the pending pels an item: a rectangle when they are all of one
    /// colour, else their picture.
    pub fn settle(&mut self, surface: &Surface) {
        let Some(r) = self.pending.take() else { return };
        let (width, w, h) = (surface.width as usize, r.width() as usize, r.height() as usize);
        let rows = || (r.y0..r.y1).map(|y| &surface.buffer[y as usize * width + r.x0 as usize..][..w]);
        let y = surface.height as i32 - r.y1;
        let first = surface.buffer[r.y0 as usize * width + r.x0 as usize] & RGB_MASK;
        let drawing = if rows().flatten().all(|&p| p & RGB_MASK == first) {
            PageDrawing::Rect { x: r.x0 as f32, y: y as f32, w: w as f32, h: h as f32, color: first }
        } else {
            self.pictured = self.pictured.saturating_add(area(r) as u64);
            let mut rgb = Vec::with_capacity(w * h * 3);
            for p in rows().flatten() { rgb.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8]); }
            PageDrawing::Picture { x: r.x0, y, w: w as u32, h: h as u32,
                                   zlib_rgb: miniz_oxide::deflate::compress_to_vec_zlib(&rgb, COMPRESSION) }
        };
        // (Its pels are as they are: no clip of what follows is theirs.)
        self.add(PageItem { drawing, clip: Vec::new() });
    }

    fn push(&mut self, drawing: PageDrawing) {
        let clip = match &self.clip { Clip::By(rects) => rects.clone(), Clip::None | Clip::Finely => Vec::new() };
        self.add(PageItem { drawing, clip });
    }

    fn add(&mut self, item: PageItem) {
        self.bytes += item.bytes();
        self.items.push(item);
    }
}

/// The columns the text of `op` can touch: its characters, and a line's
/// height more on either side for what leans out of them.
fn text_columns(op: &DrawOp) -> Option<(i32, i32)> {
    let (x, text, spec) = match op {
        DrawOp::Text { x, text, cjk, .. } => (*x, text, FontSpec { cjk: *cjk, ..FontSpec::system() }),
        DrawOp::TextFont { x, text, font, .. } => (*x, text, *font),
        _ => return None,
    };
    let more = font::metrics(spec).line_height.max(1);
    Some((x.saturating_sub(more), x.saturating_add(font::text_width(text, spec)).saturating_add(more)))
}

/// The middle of pel `v` along either axis.
fn mid(v: i32) -> f32 { v as f32 + 0.5 }

/// Where the middle of a brush `width` pels wide lies from the middle of
/// the pel it is stamped at: an even one reaches a pel further up and right.
fn brush_shift(width: u32) -> f32 { if width.is_multiple_of(2) { 0.5 } else { 0.0 } }

/// What `op` is on a page of `surface`'s size.
fn said(op: &DrawOp, surface: &Surface) -> Said {
    match op {
        DrawOp::Clear => Said::Cover(super::surface::SURFACE_BLANK),
        DrawOp::Box { mix, .. } | DrawOp::Line { mix, .. } | DrawOp::Pel { mix, .. } | DrawOp::TextFont { mix, .. }
        | DrawOp::GlyphRun { mix, .. } if *mix != Mix::Overpaint => {
            if *mix == Mix::LeaveAlone { Said::Nothing } else { Said::Pels }
        }
        &DrawOp::Box { x1, y1, x2, y2, color, fill, .. } => {
            // One pel past the page is as good as any further.
            let limit = |v: i32| v.clamp(-1, surface.width.max(surface.height) as i32 + 1);
            let (left, right) = (limit(x1.min(x2)), limit(x1.max(x2)));
            let (bottom, top) = (limit(y1.min(y2)), limit(y1.max(y2)));
            if !fill {
                let corners = [(left, bottom), (right, bottom), (right, top), (left, top)];
                return outlines(vec![(corners.iter().map(|&(x, y)| (mid(x), mid(y))).collect(), true)],
                                PageStroke { color, width: 1.0, style: SOLID_LINE });
            }
            if left <= 0 && bottom <= 0 && right >= surface.width as i32 - 1 && top >= surface.height as i32 - 1 {
                return Said::Cover(color);
            }
            Said::Drawings(vec![PageDrawing::Rect {
                x: left as f32, y: bottom as f32, w: (right - left + 1) as f32, h: (top - bottom + 1) as f32, color,
            }])
        }
        &DrawOp::Line { x1, y1, x2, y2, color, style, .. } => {
            if [(x1, y1), (x2, y2)].iter().any(far) { return Said::Pels; }
            outlines(vec![(vec![(mid(x1), mid(y1)), (mid(x2), mid(y2))], false)], PageStroke { color, width: 1.0, style })
        }
        DrawOp::Text { x, y, text, color, cjk } => {
            let spec = FontSpec { cjk: *cjk, ..FontSpec::system() };
            text_drawing(text, *x, y.saturating_add(font::metrics(spec).descent), *color, spec)
        }
        DrawOp::TextFont { x, y, text, color, font, .. } => text_drawing(text, *x, *y, *color, *font),
        DrawOp::GlyphRun { glyphs, color, font, matrix, .. } => {
            if !glyph_transform::drawable(*matrix) { return Said::Nothing; }
            let glyphs = glyphs.iter().take(MAX_RUN_GLYPHS).map(|&(ch, x, y)| placed(ch, *font, x as f32, y as f32)).collect();
            Said::Drawings(vec![PageDrawing::Text { glyphs, matrix: *matrix, color: *color }])
        }
        DrawOp::Shape { points, closed, fill, stroke } => {
            let boundary = u32::from(fill.is_some() && stroke.is_none());
            figures_drawing(&[(points, *closed)], None, closed.then_some(FillRule::Alternate), true, boundary, *fill, *stroke)
        }
        DrawOp::Figures { figures, rule, boundary, fill, stroke } => {
            let figures: Vec<_> = figures.iter().map(|(p, c)| (p.as_slice(), *c)).collect();
            figures_drawing(&figures, None, *rule, *boundary != 0 || fill.is_none(), *boundary, *fill, *stroke)
        }
        DrawOp::Fine { shape, points } => match shape.as_ref() {
            DrawOp::Shape { points: pels, closed, fill, stroke } => {
                let boundary = u32::from(fill.is_some() && stroke.is_none());
                figures_drawing(&[(pels, *closed)], Some(points), closed.then_some(FillRule::Alternate), true, boundary, *fill, *stroke)
            }
            DrawOp::Figures { figures, rule, boundary, fill, stroke } => {
                let figures: Vec<_> = figures.iter().map(|(p, c)| (p.as_slice(), *c)).collect();
                figures_drawing(&figures, Some(points), *rule, *boundary != 0 || fill.is_none(), *boundary, *fill, *stroke)
            }
            other => said(other, surface),
        },
        // (Pels one by one are most often a picture's: they join.)
        DrawOp::Pel { .. } | DrawOp::Pels { .. } | DrawOp::Blit { .. } | DrawOp::BlitAlpha { .. } | DrawOp::Smooth { .. } => Said::Pels,
    }
}

fn far(&(x, y): &(i32, i32)) -> bool { !(-FAR..=FAR).contains(&x) || !(-FAR..=FAR).contains(&y) }

/// The outlines of `figures`. PDF draws no line that has no length, and
/// ends a flat figure that goes back to its start half a brush short: the
/// first are squares of the brush's size, the second lines from end to end.
fn outlines(figures: Vec<Figure>, stroke: PageStroke) -> Said {
    let (mut lines, mut drawings) = (Vec::new(), Vec::new());
    for (points, closed) in figures {
        let Some(&a) = points.first() else { continue };
        let apart = |p: (f32, f32), q: (f32, f32)| (p.0 - q.0).hypot(p.1 - q.1);
        let farthest = |from| points.iter().copied().fold(from, |f, p| if apart(from, p) > apart(from, f) { p } else { f });
        let (from, to) = (farthest(a), farthest(farthest(a)));
        let length = apart(from, to);
        if length <= NEAR {
            // (The pel is the first of the style.)
            if stroke.style & 0x8000 != 0 {
                let half = stroke.width / 2.0;
                drawings.push(PageDrawing::Rect { x: a.0 - half, y: a.1 - half, w: stroke.width, h: stroke.width, color: stroke.color });
            }
            continue;
        }
        let off = |p: &(f32, f32)| ((to.0 - from.0) * (p.1 - from.1) - (to.1 - from.1) * (p.0 - from.0)).abs() / length;
        let flat = stroke.style == SOLID_LINE && points.len() > 1 && (closed || points.len() > 2) && points.iter().all(|p| off(p) <= NEAR);
        lines.push(if flat { (vec![from, to], false) } else { (points, closed) });
    }
    if !lines.is_empty() { drawings.push(PageDrawing::Path { figures: lines, fill: None, stroke: Some(stroke) }); }
    if drawings.is_empty() { Said::Nothing } else { Said::Drawings(drawings) }
}

fn placed(ch: char, spec: FontSpec, x: f32, y: f32) -> PlacedGlyph {
    let (face, size) = font::glyph_face(ch, spec);
    PlacedGlyph { ch, face, size, x, y }
}

/// `text` from `(x, y)` on, each character where `font::draw_text` has it.
fn text_drawing(text: &str, x: i32, y: i32, color: u32, spec: FontSpec) -> Said {
    let snap = font::snaps_stems(spec);
    let mut pen = 0.0f32;
    let glyphs: Vec<PlacedGlyph> = text.chars().map(|ch| {
        let mut g = placed(ch, spec, x as f32, y as f32);
        g.x += if snap || g.face == GlyphFace::Bitmap { pen.round() } else { pen };
        pen += font::char_advance(ch, spec);
        g
    }).collect();
    if glyphs.is_empty() { return Said::Nothing; }
    Said::Drawings(vec![PageDrawing::Text { glyphs, matrix: glyph_transform::IDENTITY, color }])
}

/// The figures of a [`DrawOp::Shape`] or [`DrawOp::Figures`] as a path:
/// `exact` has their points before they were rounded to pels, `centres`
/// says whether pels are inside by their middles (else by the top-left
/// rule, which keeps `x1..x2` and `y1 + 1..y2 + 1`). A boundary brush is an
/// outline in the fill's colour.
fn figures_drawing(figures: &[(&[(i32, i32)], bool)], exact: Option<&Vec<Vec<(f32, f32)>>>, rule: Option<FillRule>, centres: bool,
                   boundary: u32, fill: Option<AreaFill>, stroke: Option<Stroke>) -> Said {
    let plain = |f: &AreaFill| f.pattern.is_solid() && f.mix == Mix::Overpaint;
    if fill.as_ref().is_some_and(|f| !plain(f)) || stroke.is_some_and(|s| s.mix != Mix::Overpaint) { return Said::Pels; }
    if figures.iter().any(|(pels, _)| pels.iter().any(far)) { return Said::Pels; }
    let fill = fill.map(|f| f.pattern.fg).zip(rule);
    // A stroke beside a boundary brush: the pels of the brush that the
    // stroke leaves are the fill's.
    if stroke.is_some() && fill.is_some() && boundary > 1 { return Said::Pels; }
    let stroke = match (stroke, fill) {
        (Some(s), _) => Some((s.color, s.width.clamp(1, MAX_STROKE_WIDTH), s.style)),
        (None, Some((color, _))) if boundary > 0 => Some((color, boundary.min(MAX_BOUNDARY_WIDTH), SOLID_LINE)),
        (None, _) => None,
    };
    // The points, each moved from its pel's lower left corner by `by`.
    let moved = |by: (f32, f32)| -> Vec<Figure> {
        let mut left = super::surface::MAX_FIGURE_POINTS;
        figures.iter().enumerate().map(|(i, (pels, closed))| {
            let points: Vec<(f32, f32)> = match exact.filter(|e| e.len() == figures.len()) {
                Some(e) => e[i].iter().take(left).map(|&(x, y)| (x + by.0, y + by.1)).collect(),
                None => pels.iter().take(left).map(|&(x, y)| (x as f32 + by.0, y as f32 + by.1)).collect(),
            };
            left -= points.len();
            (points, *closed)
        }).filter(|(points, _)| !points.is_empty()).collect()
    };
    let mut drawings = Vec::new();
    if let Some(fill) = fill {
        let figures = moved(if centres { (0.5, 0.5) } else { (0.0, 1.0) });
        if !figures.is_empty() { drawings.push(PageDrawing::Path { figures, fill: Some(fill), stroke: None }); }
    }
    if let Some((color, width, style)) = stroke {
        let middle = 0.5 + brush_shift(width);
        if let Said::Drawings(lines) = outlines(moved((middle, middle)), PageStroke { color, width: width as f32, style }) {
            // The common case is one path: filled, then outlined.
            match (&mut drawings[..], &lines[..]) {
                ([PageDrawing::Path { figures, stroke, .. }], [PageDrawing::Path { figures: same, stroke: line, .. }]) if figures == same => *stroke = *line,
                _ => drawings.extend(lines),
            }
        }
    }
    if drawings.is_empty() { Said::Nothing } else { Said::Drawings(drawings) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> Surface {
        let mut s = Surface::new(40, 20);
        s.record_page();
        s
    }

    fn fill(x1: i32, y1: i32, x2: i32, y2: i32, color: u32, mix: Mix) -> DrawOp {
        DrawOp::Box { x1, y1, x2, y2, color, fill: true, mix }
    }

    fn rect(x: i32, y: i32, w: i32, h: i32, color: u32) -> PageDrawing {
        PageDrawing::Rect { x: x as f32, y: y as f32, w: w as f32, h: h as f32, color }
    }

    fn drawings(s: &mut Surface) -> Vec<PageDrawing> { s.take_page().into_iter().map(|i| i.drawing).collect() }

    /// Pels written past the operations, and moved ones, are on the page in
    /// their turn.
    #[test]
    fn pels_written_directly_are_recorded_in_order() {
        let mut s = page();
        s.draw(fill(0, 0, 39, 19, 0x00FF_FFFF, Mix::Overpaint));
        s.put_span(3, 4, &[7, 7, 7]);
        s.draw(fill(3, 4, 4, 4, 9, Mix::Overpaint));
        s.put_row(19, &[5; 40]);
        assert_eq!(drawings(&mut s), [rect(3, 4, 3, 1, 7), rect(3, 4, 2, 1, 9), rect(0, 19, 40, 1, 5)]);
        assert!(s.take_page().is_empty(), "taken once");
        // What is moved is a picture of where it was and went.
        s.draw(fill(0, 0, 19, 9, 1, Mix::Overpaint));
        s.draw(fill(0, 0, 4, 9, 3, Mix::Overpaint));
        s.scroll(0, 0, 20, 10, 10, 0);
        let moved = drawings(&mut s);
        assert_eq!(moved[..2], [rect(0, 0, 20, 10, 1), rect(0, 0, 5, 10, 3)]);
        let [PageDrawing::Picture { x, y, w, h, zlib_rgb }] = &moved[2..] else { panic!("{moved:?}") };
        let rgb = miniz_oxide::inflate::decompress_to_vec_zlib(zlib_rgb).unwrap();
        let end = (*x + *w as i32, *y + *h as i32);
        assert_eq!((end, rgb.len()), ((20, 10), *w as usize * *h as usize * 3));
        let blue = |px: i32| rgb[(px - x) as usize * 3 + 2];
        assert_eq!([10, 14, 15, 19].map(blue), [3, 3, 1, 1], "the part moved to column 10");
    }

    /// Changed pels far from one another are pieces of their own, and
    /// those beside one another one.
    #[test]
    fn pieces_join_only_where_that_adds_no_pels() {
        let mut s = page();
        s.draw(fill(0, 0, 39, 19, 0, Mix::Overpaint));
        s.take_page();
        s.draw(fill(0, 0, 4, 4, 6, Mix::Xor));
        s.draw(fill(5, 0, 9, 4, 6, Mix::Xor));
        s.draw(fill(30, 10, 34, 14, 6, Mix::Xor));
        assert_eq!(drawings(&mut s), [rect(0, 0, 10, 5, 6), rect(30, 10, 5, 5, 6)]);
    }

    /// Other surfaces keep nothing, and the bytes are those of the items.
    #[test]
    fn only_a_page_records() {
        let mut s = Surface::new(40, 20);
        s.draw(fill(0, 0, 4, 4, 6, Mix::Overpaint));
        assert_eq!((s.page_bytes(), s.take_page().len()), (0, 0));
        let mut s = page();
        s.draw(fill(0, 0, 4, 4, 6, Mix::Overpaint));
        s.draw(fill(100, 100, 104, 104, 6, Mix::Overpaint));
        assert_eq!(s.page_bytes(), size_of::<PageItem>(), "nothing of what lies off the page");
        s.take_page();
        assert_eq!(s.page_bytes(), 0);
    }

    /// Patterns, and a boundary brush under a stroke, are pels; a stroke
    /// beside a plain fill is one path.
    #[test]
    fn figures_pdf_cannot_say_are_pels() {
        use crate::gui::surface::Pattern;
        let square = vec![(2, 2), (12, 2), (12, 12), (2, 12)];
        let wide = Stroke { color: 1, mix: Mix::Overpaint, style: SOLID_LINE, width: 2 };
        let stroke = Some(wide);
        let plain = AreaFill { pattern: Pattern::solid(8), mix: Mix::Overpaint, back_mix: None };
        let hatched = AreaFill { pattern: Pattern { rows: [0xAA; 8], ..Pattern::solid(8) }, ..plain };
        let said = |fill, boundary| figures_drawing(&[(&square, true)], None, Some(FillRule::Winding), true, boundary, Some(fill), stroke);
        assert!(matches!(said(hatched, 1), Said::Pels));
        assert!(matches!(said(plain, 3), Said::Pels));
        let Said::Drawings(d) = said(plain, 1) else { panic!("a path") };
        // (An even brush's middle is not the area's.)
        let [PageDrawing::Path { figures: inside, fill: Some(f), stroke: None }, PageDrawing::Path { figures: line, fill: None, stroke: Some(s) }] = &d[..]
            else { panic!("{d:?}") };
        assert_eq!((inside[0].0[0], *f, line[0].0[0], s.width), ((2.5, 2.5), (8, FillRule::Winding), (3.0, 3.0), 2.0));
        // Without its boundary the area keeps the pels its rule gives it,
        // and the line lies where a line does.
        let Said::Drawings(d) = figures_drawing(&[(&square, true)], None, Some(FillRule::Winding), false, 0, Some(plain), Some(Stroke { width: 1, ..wide }))
            else { panic!("paths") };
        let [PageDrawing::Path { figures: inside, .. }, PageDrawing::Path { figures: line, .. }] = &d[..] else { panic!("{d:?}") };
        assert_eq!((inside[0].0[0], line[0].0[0]), ((2.0, 3.0), (2.5, 2.5)));
    }

    /// PDF shows no line without length, and cuts a flat figure short.
    #[test]
    fn lines_without_length_and_flat_figures_are_whole() {
        let line = |x1, y1, x2, y2, style| DrawOp::Line { x1, y1, x2, y2, color: 5, mix: Mix::Overpaint, style };
        let frame = |x1, y1, x2, y2| DrawOp::Box { x1, y1, x2, y2, color: 5, fill: false, mix: Mix::Overpaint };
        let drawn = |op| { let mut s = page(); s.draw(op); drawings(&mut s) };
        assert_eq!(drawn(line(3, 4, 3, 4, SOLID_LINE)), [rect(3, 4, 1, 1, 5)]);
        assert_eq!(drawn(line(3, 4, 3, 4, 0x7FFF)), []);
        assert_eq!(drawn(frame(3, 4, 3, 4)), [rect(3, 4, 1, 1, 5)]);
        let stroke = Some(PageStroke { color: 5, width: 1.0, style: SOLID_LINE });
        let open = |a, b| [PageDrawing::Path { figures: vec![(vec![a, b], false)], fill: None, stroke }];
        let flat = drawn(frame(3, 4, 9, 4));
        assert!(flat == open((3.5, 4.5), (9.5, 4.5)) || flat == open((9.5, 4.5), (3.5, 4.5)), "{flat:?}");
        // A dot of a wide brush is as large as the brush.
        let dot = Some(Stroke { color: 5, mix: Mix::Overpaint, style: SOLID_LINE, width: 4 });
        assert_eq!(drawn(DrawOp::Shape { points: vec![(10, 10)], closed: false, fill: None, stroke: dot }), [rect(9, 9, 4, 4, 5)]);
        // A line that ends nowhere near is its pels.
        assert_eq!(drawn(line(0, 4, i32::MAX, 4, SOLID_LINE)), [rect(0, 4, 40, 1, 5)]);
    }

    /// Text beside the page or outside the clip is not on it, and one in
    /// another mix takes only its own place from its neighbours.
    #[test]
    fn text_that_does_not_show_is_not_kept() {
        let text = |x, mix| DrawOp::TextFont { x, y: 8, text: "l".into(), color: 9, font: FontSpec { px: 6, ..FontSpec::system() }, mix };
        let mut s = page();
        s.draw(text(5000, Mix::Overpaint));
        s.draw(text(-5000, Mix::Overpaint));
        let clip = Region::from_rects(&[RRect::new(30, 0, 40, 4)]).unwrap();
        s.draw_clipped(text(2, Mix::Overpaint), Some(&clip));
        assert_eq!(drawings(&mut s), []);
        s.draw(text(2, Mix::Xor));
        let [PageDrawing::Picture { x: 0, w, .. }] = drawings(&mut s)[..] else { panic!("a picture") };
        assert!(w < 25, "{w} columns");
    }

    /// Pictures of the whole page again and again end in one.
    #[test]
    fn the_pels_compressed_have_a_bound() {
        let mut s = page();
        s.draw(fill(0, 0, 19, 19, 1, Mix::Overpaint));
        for i in 0..100 {
            s.draw(fill(0, 0, 39, 19, 0xFF, Mix::Xor));
            s.draw(fill(i % 40, 0, i % 40, 0, 7, Mix::Overpaint));
        }
        let made = drawings(&mut s).iter().filter(|d| matches!(d, PageDrawing::Picture { .. })).count();
        assert_eq!(made as u64, MAX_PICTURED_PAGES + 1);
    }

    #[test]
    fn a_flat_page_is_one_picture_of_it() {
        let mut s = page();
        s.draw(fill(0, 0, 4, 4, 6, Mix::Overpaint));
        s.draw(fill(8, 8, 9, 9, 6, Mix::Overpaint));
        s.flatten_page();
        assert!(matches!(drawings(&mut s)[..], [PageDrawing::Picture { x: 0, y: 0, w: 40, h: 20, .. }]));
    }
}
