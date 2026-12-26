// SPDX-License-Identifier: GPL-3.0-or-later

//! GPI areas, paths, polygons and curves (PMGPI).
//!
//! Between `GpiBeginArea` and `GpiEndArea`, or `GpiBeginPath` and
//! `GpiEndPath`, the line primitives build figures instead of drawing
//! ([`Figures`], `Loader::figure_part`): `GpiMove` starts a new figure;
//! `GpiLine`, `GpiPolyLine`, `GpiPartialArc`, `GpiPointArc`,
//! `GpiPolyFillet`, `GpiPolyFilletSharp` and `GpiPolySpline` extend the
//! current one from the current position; `GpiBox` and `GpiFullArc` add a
//! complete closed figure (whatever their `lControl`; the reference asks for
//! `DRO_OUTLINE`). Text and region painting inside a bracket draw nothing.
//!
//! - `GpiEndArea` closes every figure and draws them as one area
//!   (`DrawOp::Figures`): the inside by `BA_ALTERNATE` (even-odd) or
//!   `BA_WINDING` (nonzero) in the area pattern with the colours and mix of
//!   `GpiBeginArea` time, the boundary pels included (`BA_INCL`) or the
//!   bottom and right edges left out (`BA_EXCL`), the boundary lines drawn
//!   with the line attributes for `BA_BOUNDARY`. The current position moves
//!   to the start of the last figure when a closing line was needed.
//! - A path is defined once and used once: `GpiFillPath` (`FPATH_*`; open
//!   figures closed), `GpiStrokePath` (a line of the geometric width
//!   `GpiSetLineWidthGeom` along the figures, filled with the area
//!   attributes, its ends and joins `GpiSetLineEnd` / `GpiSetLineJoin`:
//!   outline polygons, `stroke_outline`), `GpiOutlinePath`
//!   (the cosmetic line attributes, open figures left open),
//!   `GpiSetClipPath` (`SCP_AND`: intersected with the current clip path;
//!   lPath 0 resets it), `GpiPathToRegion`; `GpiModifyPath(MPATH_STROKE)`
//!   turns it into the outline of that wide line, which `GpiFillPath`,
//!   `GpiSetClipPath` or `GpiPathToRegion` can then use. `GpiCloseFigure`
//!   closes the current figure of a path; the current position goes back to
//!   its start.
//! - `GpiPolygons` draws `POLYGON`s (the first starting at the current
//!   position) as one area; `POLYGON_NOFILL` leaves the inside alone.
//! - Curves (`pm_shapes.rs`): `GpiPolySpline` cubic Béziers,
//!   `GpiPolyFilletSharp` conics of the given sharpness, `GpiPolyFillet`
//!   parabolic fillets; the current position ends at the last point.
//!
//! Bounds: at most `MAX_SHAPE_POINTS` points in a bracket (more fails with
//! `PMERR_INV_LENGTH_OR_COUNT`), `MAX_POLYGONS` polygons per call, curve
//! counts by the points they read.

use std::sync::Arc;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_gpi::PsTarget;
use super::Loader;
use crate::gui::region::{FillRule, Region, SetOp};
use crate::gui::surface::{AreaFill, MAX_BOUNDARY_WIDTH, MAX_SHAPE_POINTS};
use crate::gui::DrawOp;

/// Most polygons one `GpiPolygons` call draws.
pub const MAX_POLYGONS: u32 = 4096;
/// Most points a curve call (`GpiPolySpline`, …) reads.
const MAX_CURVE_INPUT: i32 = 8190;

/// A figure: its points and whether it is closed.
pub type Figure = (Vec<(i32, i32)>, bool);

/// Each figure's points before arcs were rounded to pels (ADR-0159
/// addendum), one list a figure.
pub type ExactFigures = Vec<Vec<(f32, f32)>>;

/// The figures an area or path bracket is building, in device pels (each
/// primitive maps its points with the transforms in force when it is
/// called).
#[derive(Clone, Debug, Default)]
pub struct Figures {
    done: Vec<Figure>,
    current: Vec<(i32, i32)>,
    /// Each figure's points before arcs were rounded to pels (the pels'
    /// own for lines and boxes), for drawing at a display scale (ADR-0159
    /// addendum); `curved` once an arc added some.
    exact_done: ExactFigures,
    exact_current: Vec<(f32, f32)>,
    curved: bool,
    total: usize,
    /// The start of the current figure in world coordinates: where a
    /// closing line leaves the current position.
    start_world: (i32, i32),
}

impl Figures {
    fn room(&self, n: usize) -> bool {
        self.total + n <= MAX_SHAPE_POINTS
    }

    /// Extend the current figure from `from` (the current position, in
    /// device pels; `from_world` in world coordinates) through `pts`; false
    /// (nothing added) when the bracket would hold too many points.
    pub fn line_to(&mut self, from: (i32, i32), from_world: (i32, i32), pts: &[(i32, i32)]) -> bool {
        self.line_to_exact(from, from_world, pts, None)
    }

    /// [`Self::line_to`] with the points before they were rounded (an
    /// arc's).
    pub fn line_to_exact(&mut self, from: (i32, i32), from_world: (i32, i32), pts: &[(i32, i32)],
                         exact: Option<&[(f32, f32)]>) -> bool {
        let start = usize::from(self.current.is_empty());
        // An arc's exact points count too: a stroke makes polygons of
        // them (code review 2026-12-10).
        let n = start + exact.map_or(pts.len(), |e| e.len().max(pts.len()));
        if !self.room(n) { return false; }
        if self.current.is_empty() {
            self.current.push(from);
            self.exact_current.push(as_f32(from));
            self.start_world = from_world;
        }
        for &p in pts {
            if self.current.last() != Some(&p) { self.current.push(p); }
        }
        match exact {
            Some(e) => { self.exact_current.extend_from_slice(e); self.curved = true; }
            None => self.exact_current.extend(pts.iter().copied().map(as_f32)),
        }
        self.total += n;
        true
    }

    /// End the current figure, open.
    pub fn move_to(&mut self) {
        if !self.current.is_empty() {
            self.done.push((std::mem::take(&mut self.current), false));
            self.exact_done.push(std::mem::take(&mut self.exact_current));
        }
        self.exact_current.clear();
    }

    /// Add a complete closed figure (box, full arc).
    pub fn closed_figure(&mut self, pts: Vec<(i32, i32)>) -> bool {
        self.closed_figure_exact(pts, None)
    }

    /// [`Self::closed_figure`] with the points before they were rounded (a
    /// full arc's).
    pub fn closed_figure_exact(&mut self, pts: Vec<(i32, i32)>, exact: Option<Vec<(f32, f32)>>) -> bool {
        let n = exact.as_ref().map_or(pts.len(), |e| e.len().max(pts.len()));
        if !self.room(n) { return false; }
        self.move_to();
        self.total += n;
        let exact = match exact {
            Some(e) => { self.curved = true; e }
            None => pts.iter().copied().map(as_f32).collect(),
        };
        self.done.push((pts, true));
        self.exact_done.push(exact);
        true
    }

    /// Close the current figure; its start point in world coordinates, if
    /// there was one.
    pub fn close(&mut self) -> Option<(i32, i32)> {
        self.current.first()?;
        self.done.push((std::mem::take(&mut self.current), true));
        self.exact_done.push(std::mem::take(&mut self.exact_current));
        Some(self.start_world)
    }

    /// The start of the current figure (world coordinates) when it does
    /// not end there.
    fn open_start(&self) -> Option<(i32, i32)> {
        let (first, last) = (self.current.first()?, self.current.last()?);
        (first != last).then_some(self.start_world)
    }

    pub fn finish(self) -> Vec<Figure> {
        self.finish_exact().0
    }

    /// [`Self::finish`], and each figure's exact points when an arc added
    /// some (`None`: they are the pels).
    pub fn finish_exact(mut self) -> (Vec<Figure>, Option<ExactFigures>) {
        self.move_to();
        let exact = (self.curved && self.exact_done.len() == self.done.len()).then_some(self.exact_done);
        (self.done, exact)
    }
}

fn as_f32((x, y): (i32, i32)) -> (f32, f32) {
    (x as f32, y as f32)
}

/// `op` (a `DrawOp::Figures`) with its figures' exact points, when there
/// are some.
pub(super) fn with_exact_figures(op: DrawOp, exact: Option<ExactFigures>) -> DrawOp {
    match exact {
        Some(points) => DrawOp::Fine { shape: Box::new(op), points },
        None => op,
    }
}

/// An open area bracket.
#[derive(Clone, Debug)]
pub struct AreaBracket {
    /// `BA_*` options.
    pub options: u32,
    pub figures: Figures,
    /// The area attributes at `GpiBeginArea`.
    pub fill: AreaFill,
}

/// A presentation space's path.
#[derive(Clone, Debug)]
pub enum PathState {
    /// Between `GpiBeginPath` and `GpiEndPath`.
    Open(Figures),
    /// Defined, not used yet.
    /// Its figures, with their exact points when an arc added some
    /// (`Figures::finish_exact`), for filling and outlining at a scale.
    Defined(Vec<Figure>, Option<ExactFigures>),
    /// `GpiModifyPath(MPATH_STROKE)`: the wide line along the figures,
    /// with its exact points when an arc gave some.
    Stroked(Vec<Figure>, Stroke, Option<ExactFigures>),
}

/// What a stroked path holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stroke {
    /// The figures under a brush this many pels wide (a line one pel wide,
    /// which polygons would break up).
    Brush(u32),
    /// The outline polygons of the wide line (`stroke_outline`), filled by
    /// the nonzero rule.
    Outline,
}

/// What a primitive adds to a bracket's figures, in device pels.
pub(super) enum Part {
    /// Lines from the current position through these points.
    To(Vec<(i32, i32)>),
    /// A complete closed figure.
    Closed(Vec<(i32, i32)>),
    /// An arc from the current position through these points, with the
    /// points before they were rounded.
    ArcTo(Vec<(i32, i32)>, Vec<(f32, f32)>),
    /// A full arc, with its points before they were rounded.
    ArcClosed(Vec<(i32, i32)>, Vec<(f32, f32)>),
    /// A new figure starts (`GpiMove`).
    Move,
}

fn all_closed(figs: &[Figure]) -> Vec<Figure> {
    figs.iter().map(|(p, _)| (p.clone(), true)).collect()
}

fn rule(winding: bool) -> FillRule {
    if winding { FillRule::Winding } else { FillRule::Alternate }
}

/// Width of a geometric line (`GpiSetLineWidthGeom`) in pels.
fn geom_width(w: i32) -> u32 {
    (w.max(1) as u32).min(MAX_BOUNDARY_WIDTH)
}

/// The longest a mitred join reaches past its corner, in half-widths;
/// a sharper corner is bevelled (TODO(unverified): Warpine's limit, the
/// PM Reference names none).
const MITRE_LIMIT: f64 = 10.0;
/// Shortest segment of a wide line, in pels; closer points are one.
const MIN_STROKE_STEP: f64 = 1.0 / 64.0;
/// How far a sealed segment reaches past a join, in pels.
const SEAL_OVERLAP: f64 = 0.5;
/// Most sides of a round end or join.
const MAX_ROUND_SIDES: usize = 64;

/// The outline of a geometric line `width` pels wide along `figures`,
/// with ends `end` (`LINEEND_*`) and joins `join` (`LINEJOIN_*`; the
/// defaults flat and bevelled, as the PM Reference gives them): closed
/// polygons, all turning the same way, whose nonzero-rule union is the
/// line (each segment a rectangle; each join and end a polygon of its own).
fn stroke_outline(figures: &[Figure], width: u32, end: u32, join: u32) -> Vec<Figure> {
    let figs: Vec<(Vec<(f64, f64)>, bool)> = figures.iter()
        .map(|(p, c)| (p.iter().map(|&(x, y)| (f64::from(x), f64::from(y))).collect(), *c)).collect();
    stroke_polygons(&figs, width, end, join, false).iter().filter_map(|poly| rounded_polygon(poly)).collect()
}

/// [`stroke_outline`] along the figures' exact points (an arc's before they
/// were rounded, ADR-0159 addendum): its polygons rounded to pels, and each
/// one's exact points, for drawing at a display scale.
fn stroke_outline_exact(figures: &[Figure], exact: &ExactFigures, width: u32, end: u32, join: u32)
    -> (Vec<Figure>, ExactFigures) {
    let figs: Vec<(Vec<(f64, f64)>, bool)> = figures.iter().zip(exact)
        .map(|((_, c), e)| (e.iter().map(|&(x, y)| (f64::from(x), f64::from(y))).collect(), *c)).collect();
    stroke_polygons(&figs, width, end, join, true).iter().filter_map(|poly| {
        let pels = rounded_polygon(poly)?;
        let mut fine: Vec<(f32, f32)> = poly.iter().map(|&(x, y)| (x as f32, y as f32)).collect();
        let area: f64 = (0..poly.len()).map(|i| {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            a.0 * b.1 - b.0 * a.1
        }).sum();
        // Turning the way the pels' polygon turns (the nonzero rule).
        if area < 0.0 { fine.reverse(); }
        Some((pels, fine))
    }).unzip()
}

/// A polygon of [`stroke_polygons`] rounded to pels, turning
/// counter-clockwise; `None` when nothing of it is left.
fn rounded_polygon(poly: &[(f64, f64)]) -> Option<Figure> {
    let mut pts: Vec<(i32, i32)> = poly.iter().map(|&(x, y)| (x.round() as i32, y.round() as i32)).collect();
    pts.dedup();
    let area: i64 = (0..pts.len()).map(|i| {
        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
        a.0 as i64 * b.1 as i64 - b.0 as i64 * a.1 as i64
    }).sum();
    if area == 0 { return None; }
    if area < 0 { pts.reverse(); }
    Some((pts, true))
}

/// The polygons of [`stroke_outline`] before they are rounded: each
/// segment a rectangle, each join and end a polygon of its own.
///
/// `seal`: each segment reaches [`SEAL_OVERLAP`] past its joins, so that
/// rounding the polygons one by one (to pels, or to host pixels at a
/// display scale) opens no sliver between segments shorter than a pel, as
/// an exact arc's are.
fn stroke_polygons(figures: &[(Vec<(f64, f64)>, bool)], width: u32, end: u32, join: u32, seal: bool) -> Vec<Vec<(f64, f64)>> {
    type P = (f64, f64);
    let half = width as f64 / 2.0;
    let mut out: Vec<Vec<P>> = Vec::new();
    let unit = |a: P, b: P| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l = (dx * dx + dy * dy).sqrt();
        (dx / l, dy / l)
    };
    let round = |c: P, out: &mut Vec<Vec<P>>| {
        let n = ((half * 2.0).ceil() as usize).clamp(8, MAX_ROUND_SIDES);
        out.push((0..n).map(|i| {
            let a = i as f64 * std::f64::consts::TAU / n as f64;
            (c.0 + half * a.cos(), c.1 + half * a.sin())
        }).collect());
    };
    for (pts, closed) in figures {
        let mut p: Vec<P> = Vec::with_capacity(pts.len());
        // Points closer than [`MIN_STROKE_STEP`] are one: an exact arc's
        // neighbours can be, and a segment that short has no direction.
        for &q in pts {
            if p.last().is_none_or(|l: &P| (q.0 - l.0).hypot(q.1 - l.1) >= MIN_STROKE_STEP) { p.push(q); }
        }
        if *closed && p.len() > 2 && p.first() == p.last() { p.pop(); }
        if p.len() == 1 {
            // A point: only a round or square end shows.
            match end {
                LINEEND_ROUND => round(p[0], &mut out),
                LINEEND_SQUARE => {
                    let c = p[0];
                    out.push(vec![(c.0 - half, c.1 - half), (c.0 + half, c.1 - half), (c.0 + half, c.1 + half), (c.0 - half, c.1 + half)]);
                }
                _ => {}
            }
            continue;
        }
        if p.is_empty() { continue; }
        let closed = *closed && p.len() > 2;
        let n = p.len();
        let segs = if closed { n } else { n - 1 };
        for i in 0..segs {
            let (mut a, mut b) = (p[i], p[(i + 1) % n]);
            let d = unit(a, b);
            // Sealed: a segment reaches a little past each join, so that
            // rounding opens no sliver between it and the next.
            if seal {
                if closed || i > 0 { a = (a.0 - d.0 * SEAL_OVERLAP, a.1 - d.1 * SEAL_OVERLAP); }
                if closed || i < segs - 1 { b = (b.0 + d.0 * SEAL_OVERLAP, b.1 + d.1 * SEAL_OVERLAP); }
            }
            // A square end reaches half the width past the end point.
            if !closed && end == LINEEND_SQUARE {
                if i == 0 { a = (a.0 - d.0 * half, a.1 - d.1 * half); }
                if i == segs - 1 { b = (b.0 + d.0 * half, b.1 + d.1 * half); }
            }
            let nrm = (-d.1 * half, d.0 * half);
            out.push(vec![(a.0 + nrm.0, a.1 + nrm.1), (a.0 - nrm.0, a.1 - nrm.1),
                          (b.0 - nrm.0, b.1 - nrm.1), (b.0 + nrm.0, b.1 + nrm.1)]);
        }
        if !closed && end == LINEEND_ROUND {
            round(p[0], &mut out);
            round(p[n - 1], &mut out);
        }
        // Joins at the inner points (every point of a closed figure).
        let corners: Vec<usize> = if closed { (0..n).collect() } else { (1..n - 1).collect() };
        for i in corners {
            let (prev, c, next) = (p[(i + n - 1) % n], p[i], p[(i + 1) % n]);
            let (d1, d2) = (unit(prev, c), unit(c, next));
            let cross = d1.0 * d2.1 - d1.1 * d2.0;
            if cross.abs() < 1e-9 { continue; }
            if join == LINEJOIN_ROUND { round(c, &mut out); continue; }
            // The outer side: right of a left turn, left of a right turn.
            let s = if cross > 0.0 { -1.0 } else { 1.0 };
            let (n1, n2) = ((-d1.1 * s, d1.0 * s), (-d2.1 * s, d2.0 * s));
            let o1 = (c.0 + n1.0 * half, c.1 + n1.1 * half);
            let o2 = (c.0 + n2.0 * half, c.1 + n2.1 * half);
            if join == LINEJOIN_MITRE {
                let bis = unit((0.0, 0.0), (n1.0 + n2.0, n1.1 + n2.1));
                let cos = bis.0 * n1.0 + bis.1 * n1.1;
                if cos > 1.0 / MITRE_LIMIT {
                    let reach = half / cos;
                    out.push(vec![c, o1, (c.0 + bis.0 * reach, c.1 + bis.1 * reach), o2]);
                    continue;
                }
            }
            out.push(vec![c, o1, o2]);
        }
    }
    out
}

/// The wide line `width` pels wide along `figures`, with ends `end` and
/// joins `join`: outline polygons, or for a line one pel wide (which
/// polygons would break up) the figures under a one-pel brush.
/// With the figures' exact points (`exact`, when an arc gave some) the
/// outline is made from those, and its polygons' exact points come back
/// with it, so the line's curves are smooth at a display scale (ADR-0159
/// addendum).
fn stroked(figures: Vec<Figure>, exact: Option<ExactFigures>, width: u32, end: u32, join: u32) -> StrokedPath {
    if width <= 1 { return (figures, Stroke::Brush(1), exact); }
    match exact {
        Some(e) if e.len() == figures.len() => {
            let (f, e) = stroke_outline_exact(&figures, &e, width, end, join);
            (f, Stroke::Outline, Some(e))
        }
        _ => (stroke_outline(&figures, width, end, join), Stroke::Outline, None),
    }
}

/// A stroked path's figures, how they are drawn, and their exact points.
type StrokedPath = (Vec<Figure>, Stroke, Option<ExactFigures>);

/// How a stroked path is drawn and filled.
fn stroke_op((figures, how, exact): StrokedPath, fill: AreaFill) -> DrawOp {
    with_exact_figures(match how {
        Stroke::Brush(w) => DrawOp::Figures { figures, rule: None, boundary: w, fill: Some(fill), stroke: None },
        Stroke::Outline => DrawOp::Figures { figures, rule: Some(FillRule::Winding), boundary: 0, fill: Some(fill), stroke: None },
    }, exact)
}

impl Loader {
    /// Whether `hps` is inside an area or path bracket (text and region
    /// painting then draw nothing).
    pub(super) fn in_bracket(&self, hps: u32) -> bool {
        self.shared.window_mgr.lock_or_recover().ps_map.get(&hps)
            .is_some_and(|ps| ps.area.is_some() || matches!(ps.path, Some(PathState::Open(_))))
    }

    /// If `hps` is building an area or a path, add `part` to its figures and
    /// return the call's result (`GPI_OK`, or `GPI_ERROR` with
    /// `PMERR_INV_LENGTH_OR_COUNT` when the bracket would hold too many
    /// points); `None` when the PS draws.
    pub(super) fn figure_part(&self, tid: u32, hps: u32, part: Part) -> Option<u32> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let ps = wm.ps_map.get_mut(&hps)?;
        let from_world = ps.current_pos;
        let from = ps.coords.world_to_device().pt(from_world);
        let figures = match (&mut ps.area, &mut ps.path) {
            (Some(a), _) => &mut a.figures,
            (None, Some(PathState::Open(f))) => f,
            _ => return None,
        };
        let ok = match part {
            Part::To(pts) => figures.line_to(from, from_world, &pts),
            Part::Closed(pts) => figures.closed_figure(pts),
            Part::ArcTo(pts, exact) => figures.line_to_exact(from, from_world, &pts, Some(&exact)),
            Part::ArcClosed(pts, exact) => figures.closed_figure_exact(pts, Some(exact)),
            Part::Move => { figures.move_to(); true }
        };
        drop(wm);
        if ok { return Some(GPI_OK); }
        self.pm_error(tid, PMERR_INV_LENGTH_OR_COUNT);
        Some(GPI_ERROR)
    }

    /// The PMGPI area, path, polygon and curve calls by ordinal; `None` for
    /// other ordinals.
    pub(super) fn handle_area_call(&self, tid: u32, ordinal: u32, arg: &dyn Fn(u64) -> u32) -> Option<u32> {
        Some(match ordinal {
            352 => {
                // GpiBeginArea(HPS hps, ULONG flOptions) → BOOL
                self.gpi_begin_area(tid, arg(4), arg(8))
            }
            385 => {
                // GpiEndArea(HPS hps) → LONG
                self.gpi_end_area(tid, arg(4))
            }
            354 => {
                // GpiBeginPath(HPS hps, LONG lPath) → BOOL
                self.gpi_begin_path(tid, arg(4), arg(8))
            }
            387 => {
                // GpiEndPath(HPS hps) → BOOL
                self.gpi_end_path(tid, arg(4))
            }
            360 => {
                // GpiCloseFigure(HPS hps) → BOOL
                self.gpi_close_figure(tid, arg(4))
            }
            392 => {
                // GpiFillPath(HPS hps, LONG lPath, LONG lOptions) → LONG
                self.gpi_use_path(tid, arg(4), arg(8), arg(12), PathUse::Fill)
            }
            528 => {
                // GpiSetLineEnd(HPS hps, LONG lLineEnd) → BOOL
                self.gpi_set_line_style(tid, arg(4), arg(8), true)
            }
            529 => {
                // GpiSetLineJoin(HPS hps, LONG lLineJoin) → BOOL
                self.gpi_set_line_style(tid, arg(4), arg(8), false)
            }
            457 => {
                // GpiQueryLineEnd(HPS hps) → LONG
                self.gpi_query_line_style(tid, arg(4), true)
            }
            458 => {
                // GpiQueryLineJoin(HPS hps) → LONG
                self.gpi_query_line_style(tid, arg(4), false)
            }
            554 => {
                // GpiStrokePath(HPS hps, LONG lPath, ULONG flOptions) → LONG
                self.gpi_use_path(tid, arg(4), arg(8), arg(12), PathUse::Stroke)
            }
            563 => {
                // GpiOutlinePath(HPS hps, LONG lPath, LONG lOptions) → LONG
                self.gpi_use_path(tid, arg(4), arg(8), arg(12), PathUse::Outline)
            }
            403 => {
                // GpiModifyPath(HPS hps, LONG lPath, LONG lMode) → BOOL
                self.gpi_modify_path(tid, arg(4), arg(8), arg(12))
            }
            515 => {
                // GpiSetClipPath(HPS hps, LONG lPath, LONG lOptions) → BOOL
                self.gpi_set_clip_path(tid, arg(4), arg(8), arg(12))
            }
            559 => {
                // GpiPathToRegion(HPS hps, LONG lPath, LONG lOptions) → HRGN
                self.gpi_path_to_region(tid, arg(4), arg(8), arg(12))
            }
            650 => {
                // GpiPolygons(HPS hps, ULONG ulCount, PPOLYGON paplgn, ULONG flOptions, ULONG flModel) → LONG
                self.gpi_polygons(tid, arg(4), arg(8), arg(12), arg(16), arg(20))
            }
            413 => {
                // GpiPolyFillet(HPS hps, LONG lCount, PPOINTL aptlPoints) → LONG
                self.gpi_curve(tid, arg(4), arg(8) as i32, arg(12), Curve::Fillet)
            }
            414 => {
                // GpiPolyFilletSharp(HPS hps, LONG lCount, PPOINTL aptlPoints, PFIXED afxPoints) → LONG
                self.gpi_curve(tid, arg(4), arg(8) as i32, arg(12), Curve::Sharp(arg(16)))
            }
            417 => {
                // GpiPolySpline(HPS hps, LONG lCount, PPOINTL aptlPoints) → LONG
                self.gpi_curve(tid, arg(4), arg(8) as i32, arg(12), Curve::Spline)
            }
            _ => return None,
        })
    }

    fn gpi_begin_area(&self, tid: u32, hps: u32, options: u32) -> u32 {
        let Some(t) = self.ps_target(hps) else { return self.gpi_fail(tid, PMERR_INV_HPS) };
        if options & !(BA_BOUNDARY | BA_WINDING | BA_EXCL) != 0 { return self.gpi_fail(tid, PMERR_INV_AREA_CONTROL); }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        // Gone since `ps_target` looked (another thread's GpiDestroyPS).
        let Some(ps) = wm.ps_map.get_mut(&hps) else { drop(wm); return self.gpi_fail(tid, PMERR_INV_HPS) };
        let err = if ps.area.is_some() {
            PMERR_ALREADY_IN_AREA
        } else if matches!(ps.path, Some(PathState::Open(_))) {
            PMERR_INV_IN_PATH
        } else {
            ps.area = Some(AreaBracket { options, figures: Figures::default(), fill: t.fill() });
            return 1;
        };
        drop(wm);
        self.gpi_fail(tid, err)
    }

    fn gpi_end_area(&self, tid: u32, hps: u32) -> u32 {
        let Some(t) = self.ps_target(hps) else { return self.gpi_fail(tid, PMERR_INV_HPS) };
        let area = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(ps) = wm.ps_map.get_mut(&hps) else {
                drop(wm);
                return self.gpi_fail(tid, PMERR_INV_HPS);
            };
            let Some(area) = ps.area.take() else {
                drop(wm);
                return self.gpi_fail(tid, PMERR_NOT_IN_AREA);
            };
            // A closing line ends on the start of the last figure.
            if let Some(start) = area.figures.open_start() { ps.current_pos = start; }
            area
        };
        let o = area.options;
        let (figures, exact) = area.figures.finish_exact();
        let figures = all_closed(&figures);
        if !figures.is_empty() {
            self.draw_ps(&t, with_exact_figures(DrawOp::Figures {
                figures,
                rule: Some(rule(o & BA_WINDING != 0)),
                boundary: u32::from(o & BA_EXCL == 0),
                fill: Some(area.fill),
                stroke: if o & BA_BOUNDARY != 0 { t.stroke() } else { None },
            }, exact));
        }
        GPI_OK
    }

    fn gpi_begin_path(&self, tid: u32, hps: u32, id: u32) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let err = match wm.ps_map.get_mut(&hps) {
            None => PMERR_INV_HPS,
            Some(_) if id != 1 => PMERR_INV_PATH_ID,
            Some(ps) if ps.area.is_some() => PMERR_INV_IN_AREA,
            Some(ps) if matches!(ps.path, Some(PathState::Open(_))) => PMERR_ALREADY_IN_PATH,
            Some(ps) => {
                ps.path = Some(PathState::Open(Figures::default()));
                return 1;
            }
        };
        drop(wm);
        self.gpi_fail(tid, err)
    }

    fn gpi_end_path(&self, tid: u32, hps: u32) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let err = match wm.ps_map.get_mut(&hps) {
            None => PMERR_INV_HPS,
            Some(ps) => match ps.path.take() {
                Some(PathState::Open(f)) => {
                    let (figures, exact) = f.finish_exact();
                    ps.path = Some(PathState::Defined(figures, exact));
                    return 1;
                }
                other => { ps.path = other; PMERR_NOT_IN_PATH }
            },
        };
        drop(wm);
        self.gpi_fail(tid, err)
    }

    /// GpiCloseFigure: only in a path (outside one `PMERR_NOT_IN_PATH`, in
    /// an area `PMERR_INV_IN_AREA` — the reference forbids both without
    /// naming the error, these are Warpine's choice).
    fn gpi_close_figure(&self, tid: u32, hps: u32) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let err = match wm.ps_map.get_mut(&hps) {
            None => PMERR_INV_HPS,
            Some(ps) if ps.area.is_some() => PMERR_INV_IN_AREA,
            Some(ps) => match &mut ps.path {
                Some(PathState::Open(f)) => {
                    if let Some(start) = f.close() { ps.current_pos = start; }
                    return 1;
                }
                _ => PMERR_NOT_IN_PATH,
            },
        };
        drop(wm);
        self.gpi_fail(tid, err)
    }

    /// `GpiSetLineEnd` (`end`) or `GpiSetLineJoin`: the ends or joins of
    /// GpiStrokePath / GpiModifyPath lines.
    fn gpi_set_line_style(&self, tid: u32, hps: u32, v: u32, end: bool) -> u32 {
        if !self.check_hps(tid, hps) { return 0; }
        if v > if end { LINEEND_ROUND } else { LINEJOIN_MITRE } {
            return self.gpi_fail(tid, if end { PMERR_INV_LINE_END_ATTR } else { PMERR_INV_LINE_JOIN_ATTR });
        }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if let Some(ps) = wm.ps_map.get_mut(&hps) {
            if end { ps.line_end = v } else { ps.line_join = v }
        }
        GPI_OK
    }

    /// `GpiQueryLineEnd` (`end`) or `GpiQueryLineJoin`.
    fn gpi_query_line_style(&self, tid: u32, hps: u32, end: bool) -> u32 {
        let wm = self.shared.window_mgr.lock_or_recover();
        match wm.ps_map.get(&hps) {
            Some(ps) => if end { ps.line_end } else { ps.line_join },
            None => {
                drop(wm);
                self.pm_error(tid, PMERR_INV_HPS);
                if end { LINEEND_ERROR as u32 } else { LINEJOIN_ERROR as u32 }
            }
        }
    }

    /// Record `code` and return `GPI_ERROR` (also FALSE, `RGN_ERROR`).
    fn gpi_fail(&self, tid: u32, code: u32) -> u32 {
        self.pm_fail_value(tid, code, GPI_ERROR)
    }

    /// Take the defined path of `hps` (lPath must be 1): `Err` with the
    /// error code when it cannot be used.
    fn take_path(&self, hps: u32, id: u32) -> Result<PathState, u32> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(ps) = wm.ps_map.get_mut(&hps) else { return Err(PMERR_INV_HPS) };
        if id != 1 { return Err(PMERR_INV_PATH_ID); }
        match ps.path.take() {
            Some(p @ (PathState::Defined(..) | PathState::Stroked(..))) => Ok(p),
            other => { ps.path = other; Err(PMERR_PATH_UNKNOWN) }
        }
    }

    fn gpi_use_path(&self, tid: u32, hps: u32, id: u32, options: u32, how: PathUse) -> u32 {
        let Some(t) = self.ps_target(hps) else { return self.gpi_fail(tid, PMERR_INV_HPS) };
        let valid = match how {
            PathUse::Fill => options & !(FPATH_WINDING | FPATH_EXCL) == 0,
            PathUse::Stroke | PathUse::Outline => options == 0,
        };
        if !valid {
            let code = if how == PathUse::Fill { PMERR_INV_FILL_PATH_OPTIONS } else { PMERR_INV_RESERVED_FIELD };
            return self.gpi_fail(tid, code);
        }
        let path = match self.take_path(hps, id) {
            Ok(p) => p,
            Err(e) => return self.gpi_fail(tid, e),
        };
        let op = match (how, path) {
            (PathUse::Fill, PathState::Defined(f, exact)) => with_exact_figures(DrawOp::Figures {
                figures: all_closed(&f),
                rule: Some(rule(options & FPATH_WINDING != 0)),
                boundary: u32::from(options & FPATH_EXCL == 0),
                fill: Some(t.fill()), stroke: None,
            }, exact),
            (PathUse::Fill, PathState::Stroked(f, how, exact)) => stroke_op((f, how, exact), t.fill()),
            (PathUse::Stroke, PathState::Defined(f, exact)) =>
                stroke_op(stroked(f, exact, geom_width(t.line_width_geom), t.line_end, t.line_join), t.fill()),
            (PathUse::Outline, PathState::Defined(f, exact)) => with_exact_figures(DrawOp::Figures {
                figures: f, rule: None, boundary: 0, fill: None, stroke: t.stroke(),
            }, exact),
            // A modified path can only be filled or made a clip path or region.
            (_, PathState::Stroked(..)) => return self.gpi_fail(tid, PMERR_PATH_UNKNOWN),
            (_, PathState::Open(_)) => unreachable!("take_path returns defined paths"),
        };
        self.draw_ps(&t, op);
        GPI_OK
    }

    fn gpi_modify_path(&self, tid: u32, hps: u32, id: u32, mode: u32) -> u32 {
        if !self.check_hps(tid, hps) { return 0; }
        if mode != MPATH_STROKE { return self.gpi_fail(tid, PMERR_INV_MODIFY_PATH_MODE); }
        let (width, end, join) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(ps) = wm.ps_map.get(&hps) else { drop(wm); return self.gpi_fail(tid, PMERR_INV_HPS) };
            (geom_width(ps.coords.world_to_device().width(ps.line_width_geom)), ps.line_end, ps.line_join)
        };
        match self.take_path(hps, id) {
            Ok(PathState::Defined(f, exact)) => {
                let (f, how, exact) = stroked(f, exact, width, end, join);
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if let Some(ps) = wm.ps_map.get_mut(&hps) { ps.path = Some(PathState::Stroked(f, how, exact)); }
                1
            }
            Ok(other) => {
                // Already modified: put it back, it cannot be modified again.
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if let Some(ps) = wm.ps_map.get_mut(&hps) { ps.path = Some(other); }
                drop(wm);
                self.gpi_fail(tid, PMERR_PATH_UNKNOWN)
            }
            Err(e) => self.gpi_fail(tid, e),
        }
    }

    /// The pels of a path as a region: open figures closed, the inside by
    /// `winding`, the boundary in unless `excl`; a modified path is the
    /// outline of its wide line.
    fn path_region(path: PathState, winding: bool, excl: bool) -> Option<Region> {
        match path {
            PathState::Defined(f, _) => {
                let figs: Vec<(&[(i32, i32)], bool)> = f.iter().map(|(p, _)| (p.as_slice(), true)).collect();
                Region::from_figures(&figs, Some(rule(winding)), u32::from(!excl))
            }
            PathState::Stroked(f, how, _) => {
                let figs: Vec<(&[(i32, i32)], bool)> = f.iter().map(|(p, c)| (p.as_slice(), *c)).collect();
                match how {
                    Stroke::Brush(w) => Region::from_figures(&figs, None, w),
                    Stroke::Outline => Region::from_figures(&figs, Some(FillRule::Winding), 0),
                }
            }
            PathState::Open(_) => None,
        }
    }

    /// GpiSetClipPath: lPath 0 resets the clip path (no `SCP_AND`); lPath 1
    /// (with `SCP_AND`) intersects the current clip path with the path.
    fn gpi_set_clip_path(&self, tid: u32, hps: u32, id: u32, options: u32) -> u32 {
        if !self.check_hps(tid, hps) { return 0; }
        if options & !(SCP_WINDING | SCP_AND | SCP_EXCL) != 0 {
            return self.gpi_fail(tid, PMERR_INV_CLIP_PATH_OPTIONS);
        }
        let clip = match id {
            0 => {
                if options & SCP_AND != 0 { return self.gpi_fail(tid, PMERR_INV_CLIP_PATH_OPTIONS); }
                None
            }
            1 => {
                if options & SCP_AND == 0 { return self.gpi_fail(tid, PMERR_INV_CLIP_PATH_OPTIONS); }
                let path = match self.take_path(hps, 1) {
                    Ok(p) => p,
                    Err(e) => return self.gpi_fail(tid, e),
                };
                let Some(region) = Self::path_region(path, options & SCP_WINDING != 0, options & SCP_EXCL != 0)
                    else { return self.gpi_fail(tid, PMERR_INSUFFICIENT_MEMORY) };
                let current = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps).map(|ps| ps.clip_path.clone());
                let Some(current) = current else { return self.gpi_fail(tid, PMERR_INV_HPS) };
                let region = match current {
                    Some(c) => match Region::combine(&c, &region, SetOp::And) {
                        Some(r) => r,
                        None => return self.gpi_fail(tid, PMERR_INSUFFICIENT_MEMORY),
                    },
                    None => region,
                };
                Some(Arc::new(region))
            }
            _ => return self.gpi_fail(tid, PMERR_INV_PATH_ID),
        };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if let Some(ps) = wm.ps_map.get_mut(&hps) { ps.clip_path = clip; }
        wm.refresh_clip(hps);
        1
    }

    fn gpi_path_to_region(&self, tid: u32, hps: u32, id: u32, options: u32) -> u32 {
        if !self.check_hps(tid, hps) { return RGN_ERROR; }
        if options & !(FPATH_WINDING | FPATH_EXCL) != 0 { return self.gpi_fail(tid, PMERR_INV_FILL_PATH_OPTIONS); }
        let path = match self.take_path(hps, id) {
            Ok(p) => p,
            Err(e) => return self.gpi_fail(tid, e),
        };
        let Some(region) = Self::path_region(path, options & FPATH_WINDING != 0, options & FPATH_EXCL != 0)
            else { return self.gpi_fail(tid, PMERR_INSUFFICIENT_MEMORY) };
        match self.shared.window_mgr.lock_or_recover().regions.create(region) {
            Some(h) => h,
            None => { self.pm_error(tid, PMERR_INSUFFICIENT_MEMORY); RGN_ERROR }
        }
    }

    /// GpiPolygons: `count` POLYGONs at `ptr` as one area; the first starts
    /// at the current position. The current position is left alone (the
    /// reference does not say; unverified).
    fn gpi_polygons(&self, tid: u32, hps: u32, count: u32, ptr: u32, options: u32, model: u32) -> u32 {
        let Some(t) = self.ps_target(hps) else { return self.gpi_fail(tid, PMERR_INV_HPS) };
        if options & !(POLYGON_BOUNDARY | POLYGON_WINDING) != 0 || model & !(POLYGON_EXCL | POLYGON_NOFILL) != 0 {
            return self.gpi_fail(tid, PMERR_INV_AREA_CONTROL);
        }
        {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(ps) = wm.ps_map.get(&hps) else { drop(wm); return self.gpi_fail(tid, PMERR_INV_HPS) };
            let err = if ps.area.is_some() { Some(PMERR_ALREADY_IN_AREA) }
                else if matches!(ps.path, Some(PathState::Open(_))) { Some(PMERR_INV_IN_PATH) }
                else { None };
            drop(wm);
            if let Some(e) = err { return self.gpi_fail(tid, e); }
        }
        let Some(figures) = self.read_polygons(&t, count, ptr) else { return self.gpi_fail(tid, PMERR_INV_LENGTH_OR_COUNT) };
        let fill = (model & POLYGON_NOFILL == 0).then(|| t.fill());
        let stroke = if options & POLYGON_BOUNDARY != 0 { t.stroke() } else { None };
        if !figures.is_empty() && (fill.is_some() || stroke.is_some()) {
            self.draw_ps(&t, DrawOp::Figures {
                figures,
                rule: Some(rule(options & POLYGON_WINDING != 0)),
                boundary: u32::from(model & POLYGON_EXCL == 0),
                fill, stroke,
            });
        }
        GPI_OK
    }

    /// `count` POLYGONs at `ptr` as closed figures in device pels, the first
    /// starting at the current position; `None` for more than
    /// [`MAX_POLYGONS`] of them or `MAX_SHAPE_POINTS` points in all, or
    /// memory that cannot be read.
    fn read_polygons(&self, t: &PsTarget, count: u32, ptr: u32) -> Option<Vec<Figure>> {
        if count > MAX_POLYGONS { return None; }
        let mut figures: Vec<Figure> = Vec::new();
        let mut total = 0usize;
        for i in 0..count {
            let at = ptr.wrapping_add(i * POLYGON_SIZE);
            let (n, points) = (self.guest_read::<u32>(at)?, self.guest_read::<u32>(at.wrapping_add(4))?);
            total += n as usize + usize::from(i == 0);
            if total > MAX_SHAPE_POINTS { return None; }
            let mut pts = self.read_pointls(n, points)?;
            if i == 0 { pts.insert(0, t.pos); }
            figures.push((t.xform.pts(&pts), true));
        }
        Some(figures)
    }

    /// GpiCreatePolygonRegion: the region `GpiPolygons` fills for the same
    /// polygons and `options` (Warpine's own reading of an undescribed
    /// call, ADR-0218): with `POLYGON_BOUNDARY` the outline's pels belong
    /// to it, without it the right and bottom edges are left out.
    pub(super) fn gpi_create_polygon_region(&self, tid: u32, hps: u32, count: u32, ptr: u32, options: u32) -> u32 {
        let Some(t) = self.ps_target(hps) else { return self.gpi_fail(tid, PMERR_INV_HPS) };
        if options & !(POLYGON_BOUNDARY | POLYGON_WINDING) != 0 { return self.gpi_fail(tid, PMERR_INV_AREA_CONTROL); }
        let Some(figures) = self.read_polygons(&t, count, ptr) else { return self.gpi_fail(tid, PMERR_INV_LENGTH_OR_COUNT) };
        let figures: Vec<&[(i32, i32)]> = figures.iter().map(|(p, _)| p.as_slice()).collect();
        self.create_shape_region(tid, &figures, rule(options & POLYGON_WINDING != 0), options & POLYGON_BOUNDARY != 0)
    }

    /// `n` POINTLs at `ptr`.
    fn read_pointls(&self, n: u32, ptr: u32) -> Option<Vec<(i32, i32)>> {
        (0..n).map(|i| self.read_pointl(ptr.wrapping_add(i * 8))).collect()
    }

    /// GpiPolyFillet / GpiPolyFilletSharp / GpiPolySpline: the curve from
    /// the current position, drawn with the line attributes (or added to
    /// the bracket's figure); the current position ends at the last point.
    fn gpi_curve(&self, tid: u32, hps: u32, count: i32, ptr: u32, curve: Curve) -> u32 {
        if !self.check_hps(tid, hps) { return GPI_ERROR; }
        let multiple = match curve { Curve::Fillet => 1, Curve::Sharp(_) => 2, Curve::Spline => 3 };
        if !(0..=MAX_CURVE_INPUT).contains(&count) || count % multiple != 0 {
            return self.gpi_fail(tid, PMERR_INV_LENGTH_OR_COUNT);
        }
        if count == 0 { return GPI_OK; }
        let Some(world_pts) = self.read_pointls(count as u32, ptr) else { return self.gpi_fail(tid, PMERR_INV_COORDINATE) };
        // Curves are affine invariant: flatten them in device pels from the
        // mapped control points.
        let (xform, from) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(ps) = wm.ps_map.get(&hps) else { drop(wm); return self.gpi_fail(tid, PMERR_INV_HPS) };
            (ps.coords.world_to_device(), ps.current_pos)
        };
        let (pts, from) = (xform.pts(&world_pts), xform.pt(from));
        let path: Vec<(i32, i32)> = match curve {
            Curve::Fillet => super::pm_shapes::poly_fillet(from, &pts),
            Curve::Spline => {
                let mut out = Vec::new();
                let mut start = from;
                for c in pts.as_chunks::<3>().0 {
                    out.extend(super::pm_shapes::cubic(start, c[0], c[1], c[2]));
                    start = c[2];
                }
                out
            }
            Curve::Sharp(pfx) => {
                let mut out = Vec::new();
                let mut start = from;
                for (k, c) in pts.as_chunks::<2>().0.iter().enumerate() {
                    let Some(fx) = self.guest_read::<u32>(pfx.wrapping_add(4 * k as u32))
                        else { return self.gpi_fail(tid, PMERR_INV_SHARPNESS_PARM) };
                    let w = super::pm_shapes::fixed(fx);
                    if w < 0.0 { return self.gpi_fail(tid, PMERR_INV_SHARPNESS_PARM); }
                    out.extend(super::pm_shapes::conic(start, c[0], c[1], w));
                    start = c[1];
                }
                out
            }
        };
        let last = world_pts[world_pts.len() - 1];
        let result = match self.figure_part(tid, hps, Part::To(path.clone())) {
            Some(r) => r,
            None => {
                let Some(t) = self.ps_target_checked(hps) else { return GPI_ERROR };
                let mut line = Vec::with_capacity(path.len() + 1);
                line.push(t.dev(t.pos));
                line.extend(path);
                self.draw_path(&t, line);
                GPI_OK
            }
        };
        if result == GPI_OK { self.set_current_pos(hps, last); }
        result
    }

    /// Draw `op` through presentation space target `t`, clipped to its clip
    /// region and clip path.
    pub(super) fn draw_ps(&self, t: &PsTarget, op: DrawOp) {
        self.draw_ps_in(t, op, None);
    }

    /// [`Self::draw_ps`] inside `rect` alone (a `CHS_CLIP` string).
    pub(super) fn draw_ps_in(&self, t: &PsTarget, op: DrawOp, rect: Option<crate::gui::region::RRect>) {
        // Retained drawing (ADR-0201): an open segment keeps the operation.
        if t.retain {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if let Some(ps) = wm.ps_map.get_mut(&t.hps) { ps.segments.keep(&op, rect); }
        }
        if t.draw {
            let clip = match rect {
                Some(r) => super::pm_segment::clip_to(r, t.clip.as_deref()),
                None => t.clip.clone(),
            };
            self.draw_clipped(t.target, op, clip.as_deref());
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PathUse {
    Fill,
    Stroke,
    Outline,
}

#[derive(Clone, Copy)]
enum Curve {
    Fillet,
    /// With the address of the FIXED sharpness values.
    Sharp(u32),
    Spline,
}

#[cfg(test)]
mod tests {
    use super::super::constants::*;
    use super::super::pm_region::testing::*;

    /// The pels a stroke outline covers.
    fn covered(figs: &[super::Figure], w: u32, end: u32, join: u32) -> crate::gui::region::Region {
        let out = super::stroke_outline(figs, w, end, join);
        let slices: Vec<(&[(i32, i32)], bool)> = out.iter().map(|(p, c)| (p.as_slice(), *c)).collect();
        crate::gui::region::Region::from_figures(&slices, Some(crate::gui::region::FillRule::Winding), 0).unwrap()
    }

    /// GpiSetLineEnd: a flat end stops at the end point, a square one goes
    /// half the width past it, a round one rounds it.
    #[test]
    fn line_ends_follow_the_end_attribute() {
        let line = vec![(vec![(0, 0), (20, 0)], false)];
        let flat = covered(&line, 6, LINEEND_FLAT, LINEJOIN_BEVEL);
        assert!(flat.contains(10, 3) && flat.contains(10, -2) && !flat.contains(10, 4) && !flat.contains(10, -3), "six pels high");
        assert!(flat.contains(0, 0) && !flat.contains(-1, 0) && !flat.contains(20, 0), "flat: nothing past the ends");
        assert_eq!(covered(&line, 6, LINEEND_DEFAULT, LINEJOIN_DEFAULT), flat, "the default end is flat");
        let square = covered(&line, 6, LINEEND_SQUARE, LINEJOIN_BEVEL);
        assert!(square.contains(-3, 3) && square.contains(-3, -2) && square.contains(22, 0) && !square.contains(-4, 0),
                "square: half the width past each end");
        let round = covered(&line, 6, LINEEND_ROUND, LINEJOIN_BEVEL);
        assert!(round.contains(-3, 0) && !round.contains(-3, 3) && !round.contains(-2, 3), "round: past the end, but not its corners");
        let point = vec![(vec![(5, 5)], false)];
        assert!(covered(&point, 6, LINEEND_FLAT, LINEJOIN_BEVEL).is_empty(), "a point with flat ends shows nothing");
        assert!(covered(&point, 6, LINEEND_SQUARE, LINEJOIN_BEVEL).contains(7, 7));
    }

    /// GpiSetLineJoin: at a right-angle corner a mitre fills the outer
    /// corner square, a bevel cuts it, a round join rounds it; the inner
    /// side is filled by the segments either way.
    #[test]
    fn line_joins_follow_the_join_attribute() {
        let corner = vec![(vec![(0, 0), (20, 0), (20, 20)], false)];
        let mitre = covered(&corner, 6, LINEEND_FLAT, LINEJOIN_MITRE);
        assert!(mitre.contains(22, -2), "the mitre's square corner");
        let bevel = covered(&corner, 6, LINEEND_FLAT, LINEJOIN_BEVEL);
        assert!(bevel.contains(21, -1) && !bevel.contains(22, -1) && !bevel.contains(22, -2), "the bevel cuts it");
        assert_eq!(covered(&corner, 6, LINEEND_FLAT, LINEJOIN_DEFAULT), bevel, "the default join is bevelled");
        let round = covered(&corner, 6, LINEEND_FLAT, LINEJOIN_ROUND);
        assert!(round.contains(22, -1) && !round.contains(22, -2), "the round join between the two");
        for r in [&mitre, &bevel, &round] { assert!(r.contains(18, 2), "the inside of the corner"); }
        // A hairpin: the mitre would reach far, so it is bevelled.
        let hairpin = vec![(vec![(0, 0), (40, 0), (0, 2)], false)];
        let r = covered(&hairpin, 6, LINEEND_FLAT, LINEJOIN_MITRE);
        assert!(!r.contains(70, 0), "no spike past the limit");
        // A closed figure has joins all round and no ends.
        let square = vec![(vec![(0, 0), (20, 0), (20, 20), (0, 20)], true)];
        let r = covered(&square, 6, LINEEND_ROUND, LINEJOIN_MITRE);
        assert!(r.contains(-2, -2) && r.contains(22, 22) && !r.contains(10, 10), "hollow, mitred at every corner");
    }

    // PMGPI ordinals (doc/os2_ordinals.md).
    const BEGIN_AREA: u32 = 352;
    const END_AREA: u32 = 385;
    const BEGIN_PATH: u32 = 354;
    const END_PATH: u32 = 387;
    const CLOSE_FIGURE: u32 = 360;
    const FILL_PATH: u32 = 392;
    const STROKE_PATH: u32 = 554;
    const OUTLINE_PATH: u32 = 563;
    const MODIFY_PATH: u32 = 403;
    const SET_CLIP_PATH: u32 = 515;
    const PATH_TO_REGION: u32 = 559;
    const POLYGONS: u32 = 650;
    const POLY_FILLET: u32 = 413;
    const POLY_FILLET_SHARP: u32 = 414;
    const POLY_SPLINE: u32 = 417;
    const POLY_LINE: u32 = 415;
    const LINE: u32 = 398;
    const SET_COLOR: u32 = 517;
    const SET_LINE_WIDTH_GEOM: u32 = 532;
    const QUERY_POS: u32 = 441;
    const GPI_BOX: u32 = 356;
    const REGION_BOX: u32 = 481;
    const PTS: u32 = 0x7000;
    const POLY: u32 = 0x7800;
    const OUT: u32 = 0x7C00;

    fn poly_line(l: &super::super::Loader, hps: u32, pts: &[(i32, i32)]) -> u32 {
        put_points(l, PTS, pts);
        gpi(l, POLY_LINE, &[hps, pts.len() as u32, PTS])
    }

    fn pos(l: &super::super::Loader, hps: u32) -> (i32, i32) {
        gpi(l, QUERY_POS, &[hps, OUT]);
        (l.guest_read::<i32>(OUT).unwrap(), l.guest_read::<i32>(OUT + 4).unwrap())
    }

    /// Two overlapping squares, both counter-clockwise: (10,10)-(40,40) and
    /// (25,25)-(55,55).
    fn two_squares(l: &super::super::Loader, hps: u32) {
        move_to(l, hps, (10, 10));
        poly_line(l, hps, &[(40, 10), (40, 40), (10, 40)]);
        move_to(l, hps, (25, 25));
        poly_line(l, hps, &[(55, 25), (55, 55), (25, 55)]);
    }

    /// An area's figures keep their arcs' exact points beside the pels,
    /// one list a figure, the pels' own for lines (ADR-0159 addendum); none
    /// without an arc.
    #[test]
    fn figures_keep_their_arcs_exact_points() {
        let mut f = super::Figures::default();
        assert!(f.line_to((0, 0), (0, 0), &[(10, 0), (10, 10)]));
        f.move_to();
        let (figs, exact) = f.clone().finish_exact();
        assert_eq!(figs.len(), 1);
        assert!(exact.is_none(), "lines alone: the pels are exact");
        let arc = vec![(30, 20), (28, 26), (20, 30)];
        let arc_exact = vec![(30.0, 20.0), (27.6, 25.9), (20.3, 30.0)];
        assert!(f.line_to_exact((20, 20), (20, 20), &arc, Some(&arc_exact)));
        assert!(f.closed_figure_exact(vec![(50, 50), (60, 50), (55, 58)], Some(vec![(50.0, 50.0), (60.0, 50.0), (55.4, 58.2)])));
        let (figs, exact) = f.finish_exact();
        let exact = exact.expect("an arc gave exact points");
        assert_eq!(figs.len(), 3);
        assert_eq!(exact.len(), 3, "one list a figure");
        assert_eq!(exact[0], vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)], "a line's are its pels");
        assert_eq!(exact[1][0], (20.0, 20.0), "the arc starts at the current position");
        assert_eq!(exact[1][2], (27.6, 25.9));
        assert_eq!(exact[2][2], (55.4, 58.2));
    }

    /// A wide line along an arc is outlined from the arc's exact points
    /// (ADR-0159 addendum): one exact list a polygon, the pels' polygon its
    /// rounding, and some points between pels; without an arc there are
    /// none, and a line one pel wide keeps the figures' own.
    #[test]
    fn wide_lines_along_arcs_keep_their_exact_points() {
        let n = 24;
        let exact: Vec<(f32, f32)> = (0..=n).map(|i| {
            let a = std::f32::consts::PI * i as f32 / n as f32;
            (40.0 + 30.0 * a.cos(), 10.0 + 30.0 * a.sin())
        }).collect();
        let pels: Vec<(i32, i32)> = exact.iter().map(|&(x, y)| (x.round() as i32, y.round() as i32)).collect();
        let figs = vec![(pels, false)];
        let (out, how, fine) = super::stroked(figs.clone(), Some(vec![exact.clone()]), 6, LINEEND_ROUND, LINEJOIN_ROUND);
        assert_eq!(how, super::Stroke::Outline);
        let fine = fine.expect("exact points");
        assert_eq!(fine.len(), out.len(), "one list a polygon");
        for ((p, _), e) in out.iter().zip(&fine) {
            let mut r: Vec<(i32, i32)> = e.iter().map(|&(x, y)| (x.round() as i32, y.round() as i32)).collect();
            r.dedup();
            assert!(r == *p || r.iter().rev().copied().collect::<Vec<_>>() == *p, "the pels round the exact points");
        }
        assert!(fine.iter().flatten().any(|&(x, y)| x.fract().abs() > 0.01 || y.fract().abs() > 0.01), "between pels");
        assert!(super::stroked(figs.clone(), None, 6, LINEEND_ROUND, LINEJOIN_ROUND).2.is_none());
        let (_, how, thin) = super::stroked(figs, Some(vec![exact.clone()]), 1, LINEEND_FLAT, LINEJOIN_BEVEL);
        assert_eq!((how, thin), (super::Stroke::Brush(1), Some(vec![exact])));

        // A half circle of 90 steps, segments shorter than a pel, drawn at
        // 2×: no hole inside the band (rounding each segment's corners on
        // its own opened slivers before segments overlapped at joins).
        use crate::gui::surface::{AreaFill, Mix, Pattern, Surface};
        let exact: Vec<(f32, f32)> = (0..=90).map(|i| {
            let a = std::f32::consts::PI * i as f32 / 90.0;
            (60.0 + 30.0 * a.cos(), 10.0 + 30.0 * a.sin())
        }).collect();
        let pels: Vec<(i32, i32)> = exact.iter().map(|&(x, y)| (x.round() as i32, y.round() as i32)).collect();
        let fill = AreaFill { pattern: Pattern::solid(0xFF0000), mix: Mix::Overpaint, back_mix: None };
        let op = super::stroke_op(super::stroked(vec![(pels, false)], Some(vec![exact]), 6, LINEEND_ROUND, LINEJOIN_BEVEL), fill);
        let mut s = Surface::new(120, 50);
        s.set_dp(2.0);
        s.draw(op);
        let h = s.hires().expect("a copy");
        let (w, hh) = (h.width as i32, h.height as i32);
        let holes = (0..hh).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|&(x, y)| {
            let (px, py) = (f64::from(x) / 2.0, f64::from(hh - 1 - y) / 2.0);
            let r = (px - 60.0).hypot(py - 10.0);
            py > 11.0 && r > 28.0 && r < 32.0 && h.buffer[(y * w + x) as usize] & 0xFF_FFFF != 0xFF0000
        }).count();
        assert_eq!(holes, 0, "the band is whole at 2x");
    }

    /// An arc's exact points count toward a bracket's points, as its pels
    /// do: a stroke makes polygons of them (code review 2026-12-10: tiny
    /// arcs of one pel each brought 16 exact points apiece uncounted).
    #[test]
    fn exact_points_count_toward_a_brackets_points() {
        use crate::gui::surface::MAX_SHAPE_POINTS;
        let mut f = super::Figures::default();
        let many = vec![(0.5f32, 0.5f32); MAX_SHAPE_POINTS - 2];
        assert!(f.line_to_exact((0, 0), (0, 0), &[(1, 1)], Some(&many)));
        assert!(!f.line_to((1, 1), (1, 1), &[(2, 2), (3, 3), (4, 4)]), "the exact points took the room");
        assert!(f.line_to((1, 1), (1, 1), &[(2, 2)]));
        assert!(!f.closed_figure_exact(vec![(5, 5)], Some(vec![(5.0, 5.0); 2])), "a full arc's too");
    }

    #[test]
    fn areas_fill_by_the_alternate_or_winding_rule() {
        let (l, _, hps) = setup();
        gpi(&l, SET_COLOR, &[hps, CLR_RED]);
        assert_eq!(gpi(&l, BEGIN_AREA, &[hps, BA_NOBOUNDARY | BA_ALTERNATE]), 1);
        two_squares(&l, hps);
        assert_eq!(pel(&l, hps, 20, 20), CLR_BACKGROUND, "nothing drawn inside the bracket");
        assert_eq!(gpi(&l, END_AREA, &[hps]), GPI_OK);
        assert_eq!(pel(&l, hps, 20, 20), CLR_RED);
        assert_eq!(pel(&l, hps, 30, 30), CLR_BACKGROUND, "the overlap is outside (even-odd)");
        assert_eq!(pel(&l, hps, 50, 50), CLR_RED);
        assert_eq!(pos(&l, hps), (25, 25), "the closing line ends at the last figure's start");

        let (l, _, hps) = setup();
        gpi(&l, SET_COLOR, &[hps, CLR_RED]);
        gpi(&l, BEGIN_AREA, &[hps, BA_WINDING]);
        two_squares(&l, hps);
        gpi(&l, END_AREA, &[hps]);
        assert_eq!(pel(&l, hps, 30, 30), CLR_RED, "the overlap is inside (winding)");
    }

    #[test]
    fn area_boundary_and_exclusive_edges() {
        let (l, _, hps) = setup();
        gpi(&l, SET_COLOR, &[hps, CLR_RED]);
        // BA_EXCL: no bottom and right edges, left and top in.
        gpi(&l, BEGIN_AREA, &[hps, BA_EXCL]);
        move_to(&l, hps, (10, 10));
        poly_line(&l, hps, &[(20, 10), (20, 20), (10, 20)]);
        gpi(&l, END_AREA, &[hps]);
        assert_eq!(pel(&l, hps, 10, 15), CLR_RED);
        assert_eq!(pel(&l, hps, 15, 20), CLR_RED);
        assert_eq!(pel(&l, hps, 15, 10), CLR_BACKGROUND, "bottom edge out");
        assert_eq!(pel(&l, hps, 20, 15), CLR_BACKGROUND, "right edge out");
        // BA_INCL with a boundary in another colour: the edges are the
        // line's, the inside the area's.
        gpi(&l, BEGIN_AREA, &[hps, BA_BOUNDARY]);
        move_to(&l, hps, (50, 10));
        poly_line(&l, hps, &[(60, 10), (60, 20), (50, 20)]);
        gpi(&l, SET_COLOR, &[hps, CLR_BLUE]); // the line colour at GpiEndArea
        gpi(&l, END_AREA, &[hps]);
        assert_eq!(pel(&l, hps, 55, 15), CLR_RED, "pattern colour of GpiBeginArea time");
        assert_eq!(pel(&l, hps, 60, 15), CLR_BLUE);
        assert_eq!(pel(&l, hps, 55, 10), CLR_BLUE);
    }

    #[test]
    fn area_bracket_errors_and_box_figures() {
        let (l, _, hps) = setup();
        assert_eq!(gpi(&l, END_AREA, &[hps]), GPI_ERROR);
        assert_eq!(last_error(&l), PMERR_NOT_IN_AREA);
        assert_eq!(gpi(&l, BEGIN_AREA, &[hps, 0x100]), 0);
        assert_eq!(last_error(&l), PMERR_INV_AREA_CONTROL);
        assert_eq!(gpi(&l, BEGIN_AREA, &[hps, 0]), 1);
        assert_eq!(gpi(&l, BEGIN_AREA, &[hps, 0]), 0);
        assert_eq!(last_error(&l), PMERR_ALREADY_IN_AREA);
        assert_eq!(gpi(&l, BEGIN_PATH, &[hps, 1]), 0);
        assert_eq!(last_error(&l), PMERR_INV_IN_AREA);
        assert_eq!(gpi(&l, CLOSE_FIGURE, &[hps]), 0);
        assert_eq!(last_error(&l), PMERR_INV_IN_AREA);
        // A box inside the area is a closed figure of it.
        gpi(&l, SET_COLOR, &[hps, CLR_GREEN]);
        move_to(&l, hps, (100, 50));
        put_points(&l, PTS, &[(120, 70)]);
        assert_eq!(gpi(&l, GPI_BOX, &[hps, DRO_OUTLINE, PTS, 0, 0]), GPI_OK);
        assert_eq!(pel(&l, hps, 110, 60), CLR_BACKGROUND);
        gpi(&l, END_AREA, &[hps]);
        assert_eq!(pel(&l, hps, 110, 60), CLR_BLACK as u32, "the default colour of GpiBeginArea time");
        // Too many points in a bracket fail.
        gpi(&l, BEGIN_AREA, &[hps, 0]);
        let many: Vec<(i32, i32)> = (0..4000).map(|i| (i % 50, i / 50)).collect();
        assert_eq!(poly_line(&l, hps, &many), GPI_OK);
        assert_eq!(poly_line(&l, hps, &many), GPI_OK);
        assert_eq!(poly_line(&l, hps, &many), GPI_ERROR);
        assert_eq!(last_error(&l), PMERR_INV_LENGTH_OR_COUNT);
        gpi(&l, END_AREA, &[hps]);
    }

    /// A path of one triangle (20,10)-(60,10)-(40,50), closed.
    fn triangle_path(l: &super::super::Loader, hps: u32) {
        assert_eq!(gpi(l, BEGIN_PATH, &[hps, 1]), 1);
        move_to(l, hps, (20, 10));
        poly_line(l, hps, &[(60, 10), (40, 50)]);
        assert_eq!(gpi(l, CLOSE_FIGURE, &[hps]), 1);
        assert_eq!(gpi(l, END_PATH, &[hps]), 1);
    }

    #[test]
    fn line_end_and_join_are_set_queried_and_checked() {
        const QUERY_END: u32 = 457;
        const QUERY_JOIN: u32 = 458;
        const SET_END: u32 = 528;
        const SET_JOIN: u32 = 529;
        let (l, _, hps) = setup();
        assert_eq!(gpi(&l, QUERY_END, &[hps]), LINEEND_DEFAULT);
        assert_eq!(gpi(&l, QUERY_JOIN, &[hps]), LINEJOIN_DEFAULT);
        assert_eq!(gpi(&l, SET_END, &[hps, LINEEND_ROUND]), GPI_OK);
        assert_eq!(gpi(&l, SET_JOIN, &[hps, LINEJOIN_MITRE]), GPI_OK);
        assert_eq!((gpi(&l, QUERY_END, &[hps]), gpi(&l, QUERY_JOIN, &[hps])), (LINEEND_ROUND, LINEJOIN_MITRE));
        assert_eq!(gpi(&l, SET_END, &[hps, 4]), GPI_ERROR);
        assert_eq!(last_error(&l), PMERR_INV_LINE_END_ATTR);
        assert_eq!(gpi(&l, SET_JOIN, &[hps, 4]), GPI_ERROR);
        assert_eq!(last_error(&l), PMERR_INV_LINE_JOIN_ATTR);
        assert_eq!(gpi(&l, QUERY_END, &[hps]), LINEEND_ROUND, "a refused value changes nothing");
        assert_eq!(gpi(&l, QUERY_END, &[0xDEAD]), LINEEND_ERROR as u32);
        // A mitred, square-ended wide line reaches past its end point.
        gpi(&l, SET_COLOR, &[hps, CLR_RED]);
        gpi(&l, SET_END, &[hps, LINEEND_SQUARE]);
        gpi(&l, 532, &[hps, 8]); // GpiSetLineWidthGeom
        gpi(&l, BEGIN_PATH, &[hps, 1]);
        move_to(&l, hps, (20, 20));
        poly_line(&l, hps, &[(60, 20)]);
        gpi(&l, END_PATH, &[hps]);
        assert_eq!(gpi(&l, STROKE_PATH, &[hps, 1, 0]), GPI_OK);
        assert_eq!(pel(&l, hps, 17, 20), CLR_RED, "a square end, past the start");
        assert_eq!(pel(&l, hps, 40, 26), CLR_BACKGROUND, "four pels either side");
    }

    /// Round eight P8: a geometric line width is in world coordinates, so a
    /// model transform scaling by 2 doubles it in pels as it does the path.
    #[test]
    fn a_geometric_width_scales_with_the_transform() {
        const SET_MODEL: u32 = 538;
        const MATRIX: u32 = 0x5000;
        let (l, _, hps) = setup();
        gpi(&l, SET_COLOR, &[hps, CLR_RED]);
        // MATRIXLF: fxM11, fxM12, lM13, fxM21, fxM22, lM23, lM31, lM32, lM33.
        for (i, v) in [2 << 16, 0, 0, 0, 2 << 16, 0, 0, 0, 1].into_iter().enumerate() {
            l.guest_write::<i32>(MATRIX + 4 * i as u32, v).unwrap();
        }
        assert_eq!(gpi(&l, SET_MODEL, &[hps, 9, MATRIX, 0]), GPI_OK);
        gpi(&l, 532, &[hps, 4]); // GpiSetLineWidthGeom: 4 world units
        gpi(&l, BEGIN_PATH, &[hps, 1]);
        move_to(&l, hps, (10, 10));
        poly_line(&l, hps, &[(30, 10)]);
        gpi(&l, END_PATH, &[hps]);
        assert_eq!(gpi(&l, STROKE_PATH, &[hps, 1, 0]), GPI_OK);
        assert_eq!(pel(&l, hps, 20, 10), CLR_RED, "the line's middle, in world units");
        // Read back in device pels: the identity again.
        for (i, v) in [1 << 16, 0, 0, 0, 1 << 16, 0, 0, 0, 1].into_iter().enumerate() {
            l.guest_write::<i32>(MATRIX + 4 * i as u32, v).unwrap();
        }
        gpi(&l, SET_MODEL, &[hps, 9, MATRIX, 0]);
        assert_eq!(pel(&l, hps, 40, 23), CLR_RED, "8 pels wide: 3 above the middle");
        assert_eq!(pel(&l, hps, 40, 26), CLR_BACKGROUND, "not 12");
    }

    #[test]
    fn paths_fill_stroke_and_outline_once() {
        let (l, _, hps) = setup();
        gpi(&l, SET_COLOR, &[hps, CLR_RED]);
        triangle_path(&l, hps);
        assert_eq!(pos(&l, hps), (20, 10), "GpiCloseFigure returns to the start");
        assert_eq!(pel(&l, hps, 40, 20), CLR_BACKGROUND, "defining draws nothing");
        assert_eq!(gpi(&l, FILL_PATH, &[hps, 1, FPATH_ALTERNATE]), GPI_OK);
        assert_eq!(pel(&l, hps, 40, 20), CLR_RED);
        assert_eq!(pel(&l, hps, 20, 30), CLR_BACKGROUND);
        // The path is used up.
        assert_eq!(gpi(&l, FILL_PATH, &[hps, 1, 0]), GPI_ERROR);
        assert_eq!(last_error(&l), PMERR_PATH_UNKNOWN);

        // Outline: the cosmetic line only.
        gpi(&l, SET_COLOR, &[hps, CLR_BLUE]);
        triangle_path(&l, hps);
        assert_eq!(gpi(&l, OUTLINE_PATH, &[hps, 1, 0]), GPI_OK);
        assert_eq!(pel(&l, hps, 40, 10), CLR_BLUE);
        assert_eq!(pel(&l, hps, 40, 20), CLR_RED, "inside untouched");

        // Stroke: a geometric-width line filled with the area attributes.
        let (l, _, hps) = setup();
        gpi(&l, SET_COLOR, &[hps, CLR_GREEN]);
        gpi(&l, SET_LINE_WIDTH_GEOM, &[hps, 6]);
        triangle_path(&l, hps);
        assert_eq!(gpi(&l, STROKE_PATH, &[hps, 1, 0]), GPI_OK);
        assert_eq!(pel(&l, hps, 40, 8), CLR_GREEN, "the wide line reaches below the edge");
        assert_eq!(pel(&l, hps, 40, 12), CLR_GREEN);
        assert_eq!(pel(&l, hps, 40, 25), CLR_BACKGROUND, "the inside is not filled");
        // Errors.
        assert_eq!(gpi(&l, STROKE_PATH, &[hps, 1, 1]), GPI_ERROR);
        assert_eq!(last_error(&l), PMERR_INV_RESERVED_FIELD);
        assert_eq!(gpi(&l, FILL_PATH, &[hps, 2, 0]), GPI_ERROR);
        assert_eq!(last_error(&l), PMERR_INV_PATH_ID);
        assert_eq!(gpi(&l, FILL_PATH, &[hps, 1, 0x40]), GPI_ERROR);
        assert_eq!(last_error(&l), PMERR_INV_FILL_PATH_OPTIONS);
        assert_eq!(gpi(&l, BEGIN_PATH, &[hps, 2]), 0);
        assert_eq!(last_error(&l), PMERR_INV_PATH_ID);
        assert_eq!(gpi(&l, END_PATH, &[hps]), 0);
        assert_eq!(last_error(&l), PMERR_NOT_IN_PATH);
        assert_eq!(gpi(&l, CLOSE_FIGURE, &[hps]), 0);
        assert_eq!(last_error(&l), PMERR_NOT_IN_PATH);
        gpi(&l, BEGIN_PATH, &[hps, 1]);
        assert_eq!(gpi(&l, BEGIN_PATH, &[hps, 1]), 0);
        assert_eq!(last_error(&l), PMERR_ALREADY_IN_PATH);
        assert_eq!(gpi(&l, BEGIN_AREA, &[hps, 0]), 0);
        assert_eq!(last_error(&l), PMERR_INV_IN_PATH);
        assert_eq!(gpi(&l, FILL_PATH, &[hps, 1, 0]), GPI_ERROR, "still open");
        assert_eq!(last_error(&l), PMERR_PATH_UNKNOWN);
    }

    #[test]
    fn modified_paths_and_clip_paths() {
        let (l, _, hps) = setup();
        gpi(&l, SET_LINE_WIDTH_GEOM, &[hps, 4]);
        triangle_path(&l, hps);
        assert_eq!(gpi(&l, MODIFY_PATH, &[hps, 1, 5]), 0);
        assert_eq!(last_error(&l), PMERR_INV_MODIFY_PATH_MODE);
        assert_eq!(gpi(&l, MODIFY_PATH, &[hps, 1, MPATH_STROKE]), 1);
        assert_eq!(gpi(&l, MODIFY_PATH, &[hps, 1, MPATH_STROKE]), 0, "only once");
        // A modified path as a clip path: only the wide line's pels draw.
        assert_eq!(gpi(&l, SET_CLIP_PATH, &[hps, 1, SCP_WINDING | SCP_AND]), 1);
        gpi(&l, SET_COLOR, &[hps, CLR_RED]);
        move_to(&l, hps, (0, 0));
        put_points(&l, PTS, &[(199, 99)]);
        gpi(&l, GPI_BOX, &[hps, DRO_FILL, PTS, 0, 0]);
        assert_eq!(pel(&l, hps, 40, 10), CLR_RED);
        assert_eq!(pel(&l, hps, 40, 25), CLR_BACKGROUND);
        assert_eq!(pel(&l, hps, 100, 50), CLR_BACKGROUND);
        // Reset: everything draws again.
        assert_eq!(gpi(&l, SET_CLIP_PATH, &[hps, 0, SCP_AND]), 0, "lPath 0 with SCP_AND");
        assert_eq!(last_error(&l), PMERR_INV_CLIP_PATH_OPTIONS);
        assert_eq!(gpi(&l, SET_CLIP_PATH, &[hps, 0, SCP_RESET]), 1);
        gpi(&l, SET_COLOR, &[hps, CLR_BLUE]);
        gpi(&l, GPI_BOX, &[hps, DRO_FILL, PTS, 0, 0]);
        assert_eq!(pel(&l, hps, 100, 50), CLR_BLUE);
        // A filled clip path (the triangle), intersected with a second one.
        triangle_path(&l, hps);
        assert_eq!(gpi(&l, SET_CLIP_PATH, &[hps, 1, 0]), 0, "lPath 1 needs SCP_AND");
        assert_eq!(gpi(&l, SET_CLIP_PATH, &[hps, 1, SCP_AND]), 1);
        gpi(&l, BEGIN_PATH, &[hps, 1]);
        move_to(&l, hps, (0, 0));
        poly_line(&l, hps, &[(39, 0), (39, 99), (0, 99)]);
        gpi(&l, END_PATH, &[hps]);
        assert_eq!(gpi(&l, SET_CLIP_PATH, &[hps, 1, SCP_AND]), 1);
        gpi(&l, SET_COLOR, &[hps, CLR_GREEN]);
        gpi(&l, GPI_BOX, &[hps, DRO_FILL, PTS, 0, 0]);
        assert_eq!(pel(&l, hps, 35, 15), CLR_GREEN, "in both");
        assert_eq!(pel(&l, hps, 45, 15), CLR_BLUE, "in the triangle only");
        assert_eq!(pel(&l, hps, 10, 50), CLR_BLUE, "in the half only");
    }

    #[test]
    fn path_to_region() {
        let (l, _, hps) = setup();
        triangle_path(&l, hps);
        let r = gpi(&l, PATH_TO_REGION, &[hps, 1, FPATH_ALTERNATE]);
        assert_ne!(r, RGN_ERROR);
        assert_eq!(gpi(&l, REGION_BOX, &[hps, r, OUT]), RGN_COMPLEX);
        assert_eq!(get_rect(&l, OUT), (20, 10, 61, 51), "the boundary is in");
        assert_eq!(gpi(&l, PATH_TO_REGION, &[hps, 1, 0]), RGN_ERROR, "used up");
        assert_eq!(last_error(&l), PMERR_PATH_UNKNOWN);
    }

    #[test]
    fn polygons() {
        let (l, _, hps) = setup();
        gpi(&l, SET_COLOR, &[hps, CLR_RED]);
        move_to(&l, hps, (10, 10));
        // First polygon from the current position; the second lists all.
        put_points(&l, PTS, &[(40, 10), (40, 40), (10, 40)]);
        put_points(&l, PTS + 0x100, &[(25, 25), (55, 25), (55, 55), (25, 55)]);
        for (i, (n, at)) in [(3u32, PTS), (4, PTS + 0x100)].into_iter().enumerate() {
            l.guest_write::<u32>(POLY + 8 * i as u32, n).unwrap();
            l.guest_write::<u32>(POLY + 8 * i as u32 + 4, at).unwrap();
        }
        assert_eq!(gpi(&l, POLYGONS, &[hps, 2, POLY, POLYGON_NOBOUNDARY, POLYGON_INCL]), GPI_OK);
        assert_eq!(pel(&l, hps, 20, 20), CLR_RED);
        assert_eq!(pel(&l, hps, 30, 30), CLR_BACKGROUND, "alternate");
        assert_eq!(pel(&l, hps, 50, 50), CLR_RED);
        assert_eq!(pos(&l, hps), (10, 10));
        gpi(&l, SET_COLOR, &[hps, CLR_BLUE]);
        assert_eq!(gpi(&l, POLYGONS, &[hps, 2, POLY, POLYGON_WINDING | POLYGON_BOUNDARY, POLYGON_NOFILL]), GPI_OK);
        assert_eq!(pel(&l, hps, 30, 30), CLR_BACKGROUND, "no fill");
        assert_eq!(pel(&l, hps, 40, 20), CLR_BLUE, "boundary");
        gpi(&l, SET_COLOR, &[hps, CLR_GREEN]);
        assert_eq!(gpi(&l, POLYGONS, &[hps, 2, POLY, POLYGON_WINDING, 0]), GPI_OK);
        assert_eq!(pel(&l, hps, 30, 30), CLR_GREEN, "winding");
        // Errors and bounds.
        assert_eq!(gpi(&l, POLYGONS, &[hps, 0, POLY, 0, 0]), GPI_OK, "zero draws nothing");
        assert_eq!(gpi(&l, POLYGONS, &[hps, 1, POLY, 0x80, 0]), GPI_ERROR);
        assert_eq!(last_error(&l), PMERR_INV_AREA_CONTROL);
        assert_eq!(gpi(&l, POLYGONS, &[hps, 1_000_000, POLY, 0, 0]), GPI_ERROR);
        assert_eq!(last_error(&l), PMERR_INV_LENGTH_OR_COUNT);
        l.guest_write::<u32>(POLY, 1_000_000).unwrap();
        assert_eq!(gpi(&l, POLYGONS, &[hps, 1, POLY, 0, 0]), GPI_ERROR, "too many points");
        gpi(&l, BEGIN_AREA, &[hps, 0]);
        assert_eq!(gpi(&l, POLYGONS, &[hps, 0, POLY, 0, 0]), GPI_ERROR);
        assert_eq!(last_error(&l), PMERR_ALREADY_IN_AREA);
    }

    #[test]
    fn curves_draw_and_move_the_position() {
        let (l, _, hps) = setup();
        gpi(&l, SET_COLOR, &[hps, CLR_RED]);
        move_to(&l, hps, (10, 10));
        put_points(&l, PTS, &[(10, 60), (60, 60), (60, 10)]);
        assert_eq!(gpi(&l, POLY_SPLINE, &[hps, 3, PTS]), GPI_OK);
        assert_eq!(pos(&l, hps), (60, 10));
        assert_eq!(pel(&l, hps, 60, 10), CLR_RED);
        // The cubic's midpoint is (35, 47.5).
        assert!([47, 48].iter().any(|&y| pel(&l, hps, 35, y) == CLR_RED));
        assert_eq!(gpi(&l, POLY_SPLINE, &[hps, 2, PTS]), GPI_ERROR, "not a multiple of 3");
        assert_eq!(last_error(&l), PMERR_INV_LENGTH_OR_COUNT);
        // A fillet between two lines.
        move_to(&l, hps, (100, 10));
        put_points(&l, PTS, &[(100, 60), (150, 60)]);
        assert_eq!(gpi(&l, POLY_FILLET, &[hps, 2, PTS]), GPI_OK);
        assert_eq!(pos(&l, hps), (150, 60));
        assert_eq!(pel(&l, hps, 100, 60), CLR_BACKGROUND, "the corner is cut");
        // Sharp fillets: sharpness read per fillet, negative refused.
        move_to(&l, hps, (10, 80));
        put_points(&l, PTS, &[(30, 99), (50, 80)]);
        l.guest_write::<u32>(OUT, 0x0002_0000).unwrap();
        assert_eq!(gpi(&l, POLY_FILLET_SHARP, &[hps, 2, PTS, OUT]), GPI_OK);
        assert_eq!(pos(&l, hps), (50, 80));
        l.guest_write::<i32>(OUT, -0x10000).unwrap();
        assert_eq!(gpi(&l, POLY_FILLET_SHARP, &[hps, 2, PTS, OUT]), GPI_ERROR);
        assert_eq!(last_error(&l), PMERR_INV_SHARPNESS_PARM);
        assert_eq!(gpi(&l, POLY_FILLET, &[hps, (-1i32) as u32, PTS]), GPI_ERROR);
        assert_eq!(gpi(&l, POLY_FILLET, &[hps, 0, PTS]), GPI_OK, "zero points: nothing");
        // Inside a path the curve becomes part of the figure.
        gpi(&l, BEGIN_PATH, &[hps, 1]);
        move_to(&l, hps, (120, 80));
        put_points(&l, PTS, &[(120, 99), (180, 99), (180, 80)]);
        gpi(&l, POLY_SPLINE, &[hps, 3, PTS]);
        assert_eq!(pel(&l, hps, 150, 94), CLR_BACKGROUND);
        gpi(&l, END_PATH, &[hps]);
        gpi(&l, FILL_PATH, &[hps, 1, 0]);
        assert_eq!(pel(&l, hps, 150, 88), CLR_RED);
        // A line and text inside a path draw nothing.
        gpi(&l, BEGIN_PATH, &[hps, 1]);
        put_points(&l, PTS, &[(5, 95)]);
        move_to(&l, hps, (5, 5));
        assert_eq!(gpi(&l, LINE, &[hps, PTS]), GPI_OK);
        assert_eq!(pel(&l, hps, 5, 50), CLR_BACKGROUND);
        assert_eq!(pos(&l, hps), (5, 95));
        gpi(&l, END_PATH, &[hps]);
    }
}
