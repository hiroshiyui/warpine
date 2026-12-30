// SPDX-License-Identifier: GPL-3.0-or-later

//! Drawing calls as elements (PMGPI, ADR-0250).
//!
//! Every call that puts something into a segment on OS/2 (the *GPI
//! Reference*'s "Graphic Elements and Orders") goes one way: its handler
//! reads the program's memory and checks what it was given, makes an
//! [`Element`] of it, and hands that to [`Loader::element`], which keeps it
//! in the open segment, carries it out, or both, as the actual drawing mode
//! says ([`Segments::modes`](super::pm_segment::Segments::modes)). Drawing a
//! segment (`pm_segment.rs`) carries out the same elements by the same
//! [`Loader::carry_out_element`], so a kept picture and a drawn one cannot differ.
//!
//! An element holds the call as it was made: points in world coordinates, a
//! string's bytes, an attribute's value. It holds no address of the
//! program's memory. What fails while it is carried out is the call's
//! error, or the drawing's.
//!
//! This module also draws the lines, boxes and arcs; areas, paths and
//! curves are `pm_area.rs`'s, strings `pm_text.rs`'s, bit-block transfers
//! `pm_bitmap.rs`'s.

use std::sync::Arc;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_area::{Curve, Part, PathUse};
use super::pm_attrs::{Change, Prim};
use super::pm_gpi::{line_style, Paint, PsTarget};
use super::pm_rect::Rectl;
use super::pm_shapes::{self, fixed};
use super::pm_text::StringCall;
use super::pm_xform::MatrixLf;
use super::Loader;
use crate::gui::surface::{DrawOp, Surface, SOLID_LINE};

/// A point in world coordinates.
pub type Pt = (i32, i32);

/// How an attribute call's old values are preserved (`AM_PRESERVE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Push {
    /// Not at all.
    No,
    /// Each attribute for a `GpiPop` of its own (`GpiSetAttrs`).
    Each,
    /// All for one `GpiPop` (`GpiSetColor`'s five colours).
    Together,
}

/// A call of a segment, as it was made.
#[derive(Clone)]
pub enum Element {
    /// `GpiSet*` of an attribute, `GpiSetAttrs`, `GpiSetArcParams`.
    Attrs { changes: Vec<Change>, push: Push },
    /// `GpiSetModelTransformMatrix`; `push` where the old one is preserved.
    Model { matrix: MatrixLf, option: u32, push: bool },
    /// `GpiSetCurrentPosition`, likewise.
    CurrentPosition { to: Pt, push: bool },
    /// `GpiPop` of so many.
    Pop(usize),
    /// `GpiCallSegmentMatrix` with its instance transform.
    Call { segment: u32, matrix: MatrixLf, option: u32 },
    /// `GpiSetViewingLimits`; `None` for the widest.
    ViewingLimits(Option<Rectl>),
    /// `GpiMove`.
    Move(Pt),
    /// `GpiLine`.
    Line(Pt),
    /// `GpiPolyLine`.
    PolyLine(Vec<Pt>),
    /// `GpiBox`: the opposite corner and the axes of the rounded corners.
    Box { control: u32, to: Pt, round: (i32, i32) },
    /// `GpiFullArc`, the multiplier FIXED.
    FullArc { control: u32, multiplier: u32 },
    /// `GpiPartialArc`, all but the centre FIXED.
    PartialArc { center: Pt, multiplier: u32, start: u32, sweep: u32 },
    /// `GpiPointArc`.
    PointArc(Pt, Pt),
    /// `GpiPolyFillet`, `GpiPolyFilletSharp`, `GpiPolySpline`.
    Curve { curve: Curve, points: Vec<Pt> },
    /// `GpiPolygons`: the first polygon starts at the current position.
    Polygons { polygons: Vec<Vec<Pt>>, options: u32, model: u32 },
    /// `GpiBeginArea` with its options.
    BeginArea(u32),
    /// `GpiEndArea`.
    EndArea,
    /// `GpiBeginPath`.
    BeginPath,
    /// `GpiEndPath`.
    EndPath,
    /// `GpiCloseFigure`.
    CloseFigure,
    /// `GpiModifyPath`.
    ModifyPath,
    /// `GpiFillPath`, `GpiStrokePath`, `GpiOutlinePath`.
    UsePath { how: PathUse, options: u32 },
    /// `GpiSetClipPath`: the path with its options, or no clip path.
    ClipPath(Option<u32>),
    /// `GpiPolyLineDisjoint`: a line for every two points.
    Lines(Vec<Pt>),
    /// `GpiImage`: its bits, copied.
    Image { width: u32, bits: Vec<u8> },
    /// `GpiFloodFill`: while on the colour (`FF_SURFACE`), or up to it.
    FloodFill { surface: bool, color: u32 },
    /// `GpiMarker`, `GpiPolyMarker`.
    Markers(Vec<Pt>),
    /// The `GpiCharString*` calls.
    Text(StringCall),
    /// `GpiWCBitBlt`: the bitmap by its handle.
    Bitmap { bitmap: u32, points: Vec<(i64, i64)>, rop: u8 },
    /// `GpiDrawBits`: the bits, copied.
    Bits { image: Arc<Surface>, points: Vec<(i64, i64)>, rop: u8 },
}

impl Element {
    /// About how many bytes it holds.
    pub fn bytes(&self) -> usize {
        use std::mem::{size_of, size_of_val};
        size_of::<Element>() + match self {
            Element::Attrs { changes, .. } => size_of_val(changes.as_slice()),
            Element::PolyLine(points) | Element::Lines(points) | Element::Markers(points) => size_of_val(points.as_slice()),
            Element::Curve { curve, points } => size_of_val(points.as_slice())
                + if let Curve::Sharp(s) = curve { size_of_val(s.as_slice()) } else { 0 },
            Element::Polygons { polygons, .. } => size_of_val(polygons.as_slice())
                + polygons.iter().map(|p| size_of_val(p.as_slice())).sum::<usize>(),
            Element::Image { bits, .. } => bits.len(),
            Element::Text(call) => call.bytes.len() + call.increments.as_ref().map_or(0, |v| size_of_val(v.as_slice())),
            Element::Bitmap { points, .. } => size_of_val(points.as_slice()),
            Element::Bits { image, points, .. } => size_of_val(points.as_slice())
                + image.width as usize * image.height as usize * size_of::<u32>(),
            _ => 0,
        }
    }
}

impl Loader {
    /// The end of a call that made `e`: keep it, carry it out, or both.
    /// `GPI_OK` (TRUE), or `GPI_ERROR` (FALSE) with the error recorded, and
    /// then nothing is kept.
    pub(super) fn element(&self, tid: u32, hps: u32, e: Element) -> u32 {
        self.gpi_done(tid, self.keep_or_carry_out(hps, e))
    }

    /// A call's result: `GPI_OK` or, with the error recorded, `GPI_ERROR`.
    pub(super) fn gpi_done(&self, tid: u32, done: Result<(), u32>) -> u32 {
        match done {
            Ok(()) => GPI_OK,
            Err(code) => self.pm_fail_value(tid, code, GPI_ERROR),
        }
    }

    /// [`Self::element`] without the call's end. What is kept of a call
    /// that the "stop draw" condition ended is the whole call.
    pub(super) fn keep_or_carry_out(&self, hps: u32, e: Element) -> Result<(), u32> {
        let bytes = e.bytes();
        // The room is taken first: what does not fit is not drawn either.
        let (kept, draw) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let ps = wm.ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS)?;
            let modes = ps.segments.modes();
            if modes == (true, false) { ps.segments.follow_bracket(&e)?; }
            (if modes.0 { Some(ps.segments.reserve(bytes)?) } else { None }, modes.1)
        };
        let done = if draw { self.carry_out_element(hps, &e) } else { Ok(()) };
        if let Some(key) = kept {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let ps = wm.ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS)?;
            if matches!(done, Ok(()) | Err(PMERR_STOP_DRAW_OCCURRED)) { ps.segments.keep(key, e, bytes); } else { ps.segments.release(key, bytes); }
        }
        done
    }

    /// Carry `e` out in `hps`: draw it, or change the state it sets. No
    /// lock is held between two elements.
    pub(super) fn carry_out_element(&self, hps: u32, e: &Element) -> Result<(), u32> {
        match e {
            Element::Attrs { changes, push } => self.change_attrs(hps, changes, *push),
            Element::Model { matrix, option, push } => self.change_model(hps, matrix, *option, *push),
            Element::CurrentPosition { to, push } => self.change_position(hps, *to, *push),
            Element::Pop(count) => self.pop_attrs(hps, *count),
            Element::Call { segment, matrix, option } => self.call_segment(hps, *segment, matrix, *option),
            Element::ViewingLimits(limits) => self.change_coords(hps, |c| { c.viewing_limits = *limits; Ok(()) }),
            Element::Move(to) => {
                // In an area or path bracket a move starts a new figure.
                if let Some(added) = self.figure_part(hps, Part::Move) { added?; }
                self.set_current_pos(hps, *to)
            }
            Element::Line(to) => self.draw_line(hps, *to),
            Element::PolyLine(points) => self.draw_poly_line(hps, points),
            Element::Lines(points) => points.chunks(2).try_for_each(|line| {
                self.carry_out_element(hps, &Element::Move(line[0]))?;
                self.draw_line(hps, line[1])
            }),
            Element::Image { width, bits } => self.draw_image(hps, *width, bits),
            Element::FloodFill { surface, color } => self.flood_fill(hps, *surface, *color),
            Element::Box { control, to, round } => self.draw_gpi_box(hps, *control, *to, *round),
            Element::FullArc { control, multiplier } => self.draw_full_arc(hps, *control, *multiplier),
            Element::PartialArc { center, multiplier, start, sweep } =>
                self.draw_partial_arc(hps, *center, *multiplier, *start, *sweep),
            Element::PointArc(p1, p2) => self.draw_point_arc(hps, *p1, *p2),
            Element::Curve { curve, points } => self.draw_curve(hps, curve, points),
            Element::Polygons { polygons, options, model } => self.draw_polygons(hps, polygons, *options, *model),
            Element::BeginArea(options) => self.begin_area(hps, *options),
            Element::EndArea => self.end_area(hps),
            Element::BeginPath => self.begin_path(hps),
            Element::EndPath => self.end_path(hps),
            Element::CloseFigure => self.close_figure(hps),
            Element::ModifyPath => self.modify_path(hps),
            Element::UsePath { how, options } => self.use_path(hps, *how, *options),
            Element::ClipPath(options) => self.set_clip_path(hps, *options),
            Element::Markers(points) => self.draw_markers(hps, points),
            Element::Text(call) => self.draw_string(hps, call),
            Element::Bitmap { bitmap, points, rop } => self.draw_kept_bitmap(hps, *bitmap, points, *rop),
            Element::Bits { image, points, rop } => self.draw_kept_bits(hps, image, points, *rop),
        }
    }

    // ── Lines, boxes and arcs ────────────────────────────────────────────────

    /// GpiLine.
    fn draw_line(&self, hps: u32, to: Pt) -> Result<(), u32> {
        let t = self.ps_target(hps).ok_or(PMERR_INV_HPS)?;
        if let Some(added) = self.figure_part(hps, Part::To(vec![t.dev(to)])) {
            added?;
            return self.set_current_pos(hps, to);
        }
        let ((x1, y1), (x2, y2)) = (t.dev(t.pos), t.dev(to));
        match t.stroke() {
            Some(s) if s.width == 1 =>
                self.draw_ps(&t, DrawOp::Line { x1, y1, x2, y2, color: s.color, mix: s.mix, style: s.style }),
            Some(s) => self.draw_ps(&t, DrawOp::Shape {
                points: vec![(x1, y1), (x2, y2)], closed: false, fill: None, stroke: Some(s),
            }),
            None => {}
        }
        self.set_current_pos(hps, to)
    }

    /// GpiPolyLine: one figure (a line style runs on across the corners and
    /// each pel is painted once, so XOR corners stay drawn).
    fn draw_poly_line(&self, hps: u32, points: &[Pt]) -> Result<(), u32> {
        let Some(&last) = points.last() else { return Ok(()) };
        let t = self.ps_target(hps).ok_or(PMERR_INV_HPS)?;
        let pts = t.xform.pts(points);
        if let Some(added) = self.figure_part(hps, Part::To(pts.clone())) {
            added?;
            return self.set_current_pos(hps, last);
        }
        let mut path = Vec::with_capacity(pts.len() + 1);
        path.push(t.dev(t.pos));
        path.extend(pts);
        self.draw_path(&t, path);
        self.set_current_pos(hps, last)
    }

    /// GpiBox: the current position does not move.
    fn draw_gpi_box(&self, hps: u32, control: u32, (x2, y2): Pt, (h_round, v_round): (i32, i32)) -> Result<(), u32> {
        let t = self.ps_target(hps).ok_or(PMERR_INV_HPS)?;
        let (x1, y1) = t.pos;
        // Rounded corners: quarter ellipses of these full axes (the PM
        // Reference); none when either is 0.
        if h_round > 0 && v_round > 0 {
            let outline = t.xform.pts(&pm_shapes::rounded_box((x1, y1), (x2, y2), h_round, v_round));
            if let Some(added) = self.figure_part(hps, Part::Closed(outline.clone())) { return added; }
            self.draw_area(&t, outline, control, None);
            return Ok(());
        }
        // Corners in device pels: a rotated or sheared box is a general
        // quadrilateral.
        let corners = t.xform.pts(&[(x1, y1), (x2, y1), (x2, y2), (x1, y2)]);
        if let Some(added) = self.figure_part(hps, Part::Closed(corners.clone())) { return added; }
        if t.xform.axis_aligned() {
            self.draw_box(&t, corners[0], corners[2], control);
        } else {
            self.draw_area(&t, corners, control, None);
        }
        Ok(())
    }

    /// GpiFullArc: the ellipse of the arc parameters scaled by the
    /// multiplier, centred on the current position (which does not move).
    fn draw_full_arc(&self, hps: u32, control: u32, multiplier: u32) -> Result<(), u32> {
        let mult = fixed(multiplier);
        let t = self.ps_target(hps).ok_or(PMERR_INV_HPS)?;
        let points = if t.xform.identity {
            pm_shapes::full_arc(t.pos, t.arc_params, mult)
        } else {
            pm_shapes::full_arc_mapped(&t.xform.m, t.pos, t.arc_params, mult)
        };
        let m = (!t.xform.identity).then_some(&t.xform.m);
        let exact = pm_shapes::full_arc_exact(m, t.pos, t.arc_params, mult);
        if let Some(added) = self.figure_part(hps, Part::ArcClosed(points.clone(), exact.clone())) { return added; }
        self.draw_area(&t, points, control, Some(exact));
        Ok(())
    }

    /// GpiPartialArc: a line from the current position to the start of the
    /// arc, then the arc (degrees, counter-clockwise), where the current
    /// position ends.
    fn draw_partial_arc(&self, hps: u32, center: Pt, multiplier: u32, start: u32, sweep: u32) -> Result<(), u32> {
        let (mult, start, sweep) = (fixed(multiplier), fixed(start), fixed(sweep));
        let t = self.ps_target(hps).ok_or(PMERR_INV_HPS)?;
        let world = pm_shapes::partial_arc(center, t.arc_params, mult, start, sweep);
        let end = *world.last().unwrap_or(&t.pos);
        // The arc in device pels, generated there (not mapped point by
        // point) so a scaled-up arc stays smooth.
        let arc = if t.xform.identity {
            world
        } else {
            pm_shapes::partial_arc_mapped(&t.xform.m, center, t.arc_params, mult, start, sweep)
        };
        let m = (!t.xform.identity).then_some(&t.xform.m);
        let arc_exact = pm_shapes::partial_arc_exact(m, center, t.arc_params, mult, start, sweep);
        if let Some(added) = self.figure_part(hps, Part::ArcTo(arc.clone(), arc_exact.clone())) {
            added?;
            return self.set_current_pos(hps, end);
        }
        let from = t.dev(t.pos);
        let mut points = vec![from];
        points.extend(arc);
        let mut exact = vec![(from.0 as f32, from.1 as f32)];
        exact.extend(arc_exact);
        self.draw_path_exact(&t, points, Some(exact));
        self.set_current_pos(hps, end)
    }

    /// GpiPointArc: the arc from the current position through `p1` to `p2`,
    /// where the current position ends.
    fn draw_point_arc(&self, hps: u32, p1: Pt, p2: Pt) -> Result<(), u32> {
        let t = self.ps_target(hps).ok_or(PMERR_INV_HPS)?;
        let (path, exact) = if t.xform.identity {
            (pm_shapes::point_arc(t.pos, p1, p2, t.arc_params),
             pm_shapes::point_arc_exact(None, t.pos, p1, p2, t.arc_params))
        } else {
            let m = &t.xform.m;
            (pm_shapes::point_arc_mapped(m, t.dev(t.pos), t.dev(p1), t.dev(p2), t.arc_params),
             pm_shapes::point_arc_exact(Some(m), t.dev(t.pos), t.dev(p1), t.dev(p2), t.arc_params))
        };
        // The figure builder adds the arc from the current position: its
        // points after the first.
        let rest: Vec<(f32, f32)> = exact.iter().skip(1).copied().collect();
        if let Some(added) = self.figure_part(hps, Part::ArcTo(path.clone(), rest)) {
            added?;
            return self.set_current_pos(hps, p2);
        }
        self.draw_path_exact(&t, path, Some(exact));
        self.set_current_pos(hps, p2)
    }

    // ── What they are drawn with ─────────────────────────────────────────────

    /// Draw an open path with the current line attributes.
    pub(super) fn draw_path(&self, t: &PsTarget, points: Vec<Pt>) {
        self.draw_path_exact(t, points, None);
    }

    /// [`Self::draw_path`] with the path's points before they were rounded
    /// to pels (an arc's), for a surface at a display scale (ADR-0159
    /// addendum).
    fn draw_path_exact(&self, t: &PsTarget, points: Vec<Pt>, exact: Option<Vec<(f32, f32)>>) {
        if let Some(stroke) = t.stroke() {
            self.draw_ps(t, with_exact(DrawOp::Shape { points, closed: false, fill: None, stroke: Some(stroke) }, exact));
        }
    }

    /// Draw a closed area (box, full arc), `exact` as in
    /// [`Self::draw_path_exact`]: `control` is `DRO_FILL`, `DRO_OUTLINE` or
    /// `DRO_OUTLINEFILL`; the inside takes the area pattern, the outline the
    /// line attributes.
    fn draw_area(&self, t: &PsTarget, points: Vec<Pt>, control: u32, exact: Option<Vec<(f32, f32)>>) {
        let fill = (control == DRO_FILL || control == DRO_OUTLINEFILL).then(|| t.fill());
        let stroke = if control == DRO_OUTLINE || control == DRO_OUTLINEFILL { t.stroke() } else { None };
        if fill.is_some() || stroke.is_some() {
            self.draw_ps(t, with_exact(DrawOp::Shape { points, closed: true, fill, stroke }, exact));
        }
    }

    /// Draw an upright rectangle: `control` as in [`Self::draw_area`].
    fn draw_box(&self, t: &PsTarget, (x1, y1): Pt, (x2, y2): Pt, control: u32) {
        // Patterned fills and wide or styled outlines go through the shape
        // rasteriser; plain boxes keep the cheaper box primitive.
        let plain_outline = t.line_width == 1 && line_style(t.line_type) == Some(SOLID_LINE);
        if !t.pattern.is_solid() || !plain_outline {
            self.draw_area(t, vec![(x1, y1), (x2, y1), (x2, y2), (x1, y2)], control, None);
            return;
        }
        let parts = [(true, DRO_FILL), (false, DRO_OUTLINE)];
        for (fill, _) in parts.into_iter().filter(|&(_, part)| control == part || control == DRO_OUTLINEFILL) {
            let Paint { color, mix, .. } = t.of(if fill { Prim::Area } else { Prim::Line });
            self.draw_ps(t, DrawOp::Box { x1, y1, x2, y2, color, fill, mix });
        }
    }
}

/// `shape` with its exact points (an arc's) when there are some
/// ([`DrawOp::Fine`]).
fn with_exact(shape: DrawOp, exact: Option<Vec<(f32, f32)>>) -> DrawOp {
    match exact {
        Some(points) => DrawOp::Fine { shape: Box::new(shape), points: vec![points] },
        None => shape,
    }
}
