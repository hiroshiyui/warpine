// SPDX-License-Identifier: GPL-3.0-or-later
//
// NURBS curves and surfaces for GLU (ADR-0217), drawn with OpenGL's own
// evaluators: each stretch between two knots is a Bezier curve or patch,
// whose control points come by de Boor's algorithm. A trimmed surface's
// facets are cut along its trimming curves by the tessellator.

use super::glu_tess::{self, Rule, V3};

/// `GLU_NURBS_ERROR1` and those after it.
const ERROR_1: u32 = 100_251;
pub(super) const UNSUPPORTED_ORDER: u32 = ERROR_1;
pub(super) const TOO_FEW_KNOTS: u32 = ERROR_1 + 1;
pub(super) const EMPTY_RANGE: u32 = ERROR_1 + 2;
pub(super) const DECREASING_KNOTS: u32 = ERROR_1 + 3;
pub(super) const REPEATED_KNOT: u32 = ERROR_1 + 4;
pub(super) const IN_CURVE: u32 = ERROR_1 + 5;
pub(super) const NO_CURVE_BEGUN: u32 = ERROR_1 + 6;
pub(super) const NO_MEMORY: u32 = ERROR_1 + 7;
pub(super) const PWL_IS_NO_CURVE: u32 = ERROR_1 + 8;
pub(super) const NO_CURVE: u32 = ERROR_1 + 9;
pub(super) const NO_SURFACE: u32 = ERROR_1 + 10;
pub(super) const TRIM_NOT_ENDED: u32 = ERROR_1 + 11;
pub(super) const NO_SURFACE_BEGUN: u32 = ERROR_1 + 12;
pub(super) const NOT_A_TRIM: u32 = ERROR_1 + 13;
pub(super) const TRIM_OUTSIDE: u32 = ERROR_1 + 14;
pub(super) const NO_TRIM_BEGUN: u32 = ERROR_1 + 16;
pub(super) const BAD_TRIM: u32 = ERROR_1 + 17;
pub(super) const BAD_PROPERTY: u32 = ERROR_1 + 25;
pub(super) const BAD_TYPE: u32 = ERROR_1 + 29;

/// What an error is about, in Warpine's own words.
pub(super) fn error_text(error: u32) -> Option<&'static str> {
    Some(match error {
        UNSUPPORTED_ORDER => "a spline of an order that cannot be drawn",
        TOO_FEW_KNOTS => "too few knots",
        EMPTY_RANGE => "the knots leave no range to draw",
        DECREASING_KNOTS => "knots that decrease",
        REPEATED_KNOT => "a knot repeated more often than the spline's order",
        IN_CURVE => "a curve is begun already",
        NO_CURVE_BEGUN => "no curve is begun",
        NO_MEMORY => "control points or knots that are no memory",
        PWL_IS_NO_CURVE => "a piecewise linear curve is for trimming only",
        NO_CURVE => "a curve without gluNurbsCurve",
        NO_SURFACE => "a surface without gluNurbsSurface",
        TRIM_NOT_ENDED => "gluEndTrim is missing",
        NO_SURFACE_BEGUN => "no surface is begun",
        NOT_A_TRIM => "a curve of a type that cannot trim",
        TRIM_OUTSIDE => "trimming begun outside a surface",
        NO_TRIM_BEGUN => "no trimming is begun",
        BAD_TRIM => "a trimming curve that is missing or open",
        BAD_PROPERTY => "no such property, or not that value",
        BAD_TYPE => "no such type of curve or surface",
        _ if (ERROR_1..=100_287).contains(&error) => "a NURBS error",
        _ => return None,
    })
}

/// More than Warpine draws (`GLU_OUT_OF_MEMORY`).
const TOO_MUCH: u32 = super::opengl_glu::GLU_OUT_OF_MEMORY;
/// The most steps along a patch, and over a whole surface.
const MAX_STEPS: usize = 200;
const MAX_CELLS: usize = 1 << 18;
/// The most control points of a curve or surface.
pub(super) const MAX_POINTS: usize = 1 << 18;
/// The most points of all trimming curves of a surface.
pub(super) const MAX_TRIM_POINTS: usize = 1 << 16;
/// The most patches of a surface, and the work of finding their points
/// (about 256 for a cubic one).
const MAX_PATCHES: usize = 1 << 16;
const MAX_WORK: usize = 1 << 28;
/// The most times a trimming point is looked at, by the least steps.
const MAX_TRIM_WORK: usize = 1 << 25;

/// How far apart the points drawn are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Sampling {
    /// At most so many pels.
    Path(f64),
    /// So many pels off the curve at most.
    Error(f64),
    /// So many to a unit of `u` and of `v`.
    Domain(f64, f64),
}

/// What of a surface is drawn: filled, the facets' edges, or the patches'.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Display { Fill, Polygons, Patches }

/// From a point to its place on the screen: by the matrices and the
/// viewport `gluNurbs…` was told, or OpenGL's.
#[derive(Clone, Copy, Debug)]
pub(super) struct View { /** The projection by the model's. */ pub whole: [f64; 16], pub size: [f64; 2] }

/// One direction: its order and its knots.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Knots { order: usize, at: Vec<f64> }

impl Knots {
    pub(super) fn new(order: i32, at: &[f32]) -> Result<Knots, u32> {
        let order = usize::try_from(order).ok().filter(|o| (2..=MAX_ORDER).contains(o)).ok_or(UNSUPPORTED_ORDER)?;
        if at.len() < 2 * order { return Err(TOO_FEW_KNOTS); }
        if at.iter().any(|k| !k.is_finite()) || at.windows(2).any(|w| w[1] < w[0]) { return Err(DECREASING_KNOTS); }
        if at.windows(order + 1).any(|w| w[0] == w[order]) { return Err(REPEATED_KNOT); }
        let all = Knots { order, at: at.iter().map(|&k| f64::from(k)).collect() };
        let (from, to) = all.range();
        if from >= to { return Err(EMPTY_RANGE); }
        Ok(all)
    }

    pub(super) fn points(&self) -> usize { self.at.len() - self.order }
    pub(super) fn order(&self) -> usize { self.order }

    fn range(&self) -> (f64, f64) { (self.at[self.order - 1], self.at[self.points()]) }

    /// The control points of the Bezier curve from `a` to `b`, between which
    /// no knot lies: each the spline's polar form of `a`s and `b`s.
    fn bezier(&self, points: &[Vec<f64>], a: f64, b: f64) -> Vec<Vec<f64>> { self.polar(&points[self.near(a)], a, b) }

    /// The stretch between knots `a` is in.
    fn span(&self, a: f64) -> usize { self.at.partition_point(|&k| k <= a).saturating_sub(1).clamp(self.order - 1, self.points() - 1) }

    /// The control points the curve from `a` on depends on.
    fn near(&self, a: f64) -> std::ops::RangeInclusive<usize> { let span = self.span(a); span + 1 - self.order..=span }

    /// [`Self::bezier`] of those alone.
    fn polar(&self, near: &[Vec<f64>], a: f64, b: f64) -> Vec<Vec<f64>> {
        let (degree, span) = (self.order - 1, self.span(a));
        (0..self.order).map(|j| {
            let mut d: Vec<Vec<f64>> = near.to_vec();
            for r in 1..=degree {
                let t = if r <= degree - j { a } else { b };
                for i in (r..=degree).rev() {
                    let (low, high) = (self.at[span - degree + i], self.at[span + 1 + i - r]);
                    let part = if high > low { (t - low) / (high - low) } else { 0.0 };
                    let (before, here) = d.split_at_mut(i);
                    for (v, was) in here[0].iter_mut().zip(&before[i - 1]) { *v = was * (1.0 - part) + *v * part; }
                }
            }
            d.swap_remove(degree)
        }).collect()
    }
}

/// The largest order there is; a driver's may be lower.
const MAX_ORDER: usize = 24;

/// One of a curve's maps: places, colours, …
#[derive(Clone, Debug)]
pub(super) struct Curve { pub ty: u32, pub knots: Knots, pub points: Vec<Vec<f64>> }

/// One of a surface's; its points along `v` first, those of the next `u`
/// after them.
#[derive(Clone, Debug)]
pub(super) struct Surface { pub ty: u32, pub u: Knots, pub v: Knots, pub points: Vec<Vec<f64>> }

/// The evaluators' types that hold places, and how many values each type
/// has. (One after the other, colours first.)
const MAP1_COLOR_4: u32 = 0x0D90;
const MAP2_COLOR_4: u32 = 0x0DB0;
const VALUES: [usize; 9] = [4, 1, 3, 1, 2, 3, 4, 3, 4];
const VERTEX_3: u32 = 7;
const VERTEX_4: u32 = 8;

/// How many values a point of the evaluator `ty` has.
pub(super) fn values(ty: u32, is_surface: bool) -> Option<usize> {
    VALUES.get(ty.wrapping_sub(if is_surface { MAP2_COLOR_4 } else { MAP1_COLOR_4 }) as usize).copied()
}

/// What is drawn, in OpenGL's calls.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Draw {
    Map1 { ty: u32, u: [f64; 2], order: usize, points: Vec<f32> },
    /// (`v` runs first.)
    Map2 { ty: u32, u: [f64; 2], v: [f64; 2], orders: [usize; 2], points: Vec<f32> },
    Begin(u32),
    Eval1(f64),
    Eval2(f64, f64),
    End,
}

const LINE_LOOP: u32 = 2;
const LINE_STRIP: u32 = 3;
const TRIANGLES: u32 = 4;
const QUAD_STRIP: u32 = 8;

/// The knots of all within the range all have, each once.
fn breaks<'a>(all: impl Iterator<Item = &'a Knots> + Clone) -> Result<Vec<f64>, u32> {
    let from = all.clone().map(|k| k.range().0).fold(f64::MIN, f64::max);
    let to = all.clone().map(|k| k.range().1).fold(f64::MAX, f64::min);
    if from >= to { return Err(EMPTY_RANGE); }
    let mut at: Vec<f64> = all.flat_map(|k| k.at.iter().copied()).filter(|&k| k > from && k < to).chain([from, to]).collect();
    at.sort_unstable_by(f64::total_cmp);
    at.dedup();
    Ok(at)
}

impl View {
    /// A point's place on the screen, in pels; `None` behind the eye.
    fn place(&self, p: &[f64]) -> Option<[f64; 2]> {
        let c = self.clip(p);
        (c[3] > 0.0).then(|| [0, 1].map(|i| c[i] / c[3] / 2.0 * self.size[i]))
    }

    fn clip(&self, p: &[f64]) -> [f64; 4] {
        let w = p.get(3).copied().unwrap_or(1.0);
        std::array::from_fn(|i| self.whole[i] * p[0] + self.whole[4 + i] * p[1] + self.whole[8 + i] * p[2] + self.whole[12 + i] * w)
    }

    /// Whether all points are beyond one side of what is seen.
    fn is_outside<'a>(&self, points: impl Iterator<Item = &'a Vec<f64>> + Clone) -> bool {
        let clip = points.map(|p| self.clip(p));
        [(0, 1.0), (0, -1.0), (1, 1.0), (1, -1.0), (2, 1.0), (2, -1.0)].iter().any(|&(i, s)| clip.clone().all(|c| c[i] * s > c[3]))
    }
}

/// How many steps a Bezier curve of these points is drawn in.
fn steps(points: &[&Vec<f64>], length: f64, by: f64, sampling: Sampling, view: &View) -> usize {
    let degree = (points.len() - 1) as f64;
    let n = if let Sampling::Domain(..) = sampling { (length * by).ceil() } else {
        let Some(at) = points.iter().map(|p| view.place(p)).collect::<Option<Vec<_>>>() else { return MAX_STEPS };
        match sampling {
            // Its derivative is no longer than the longest leg of its
            // control polygon, by its degree.
            Sampling::Path(most) => (at.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).fold(0.0, f64::max) * degree / most).ceil(),
            // A chord is off by an eighth of the second derivative.
            Sampling::Error(most) => {
                let bend = at.windows(3).map(|w| (w[2][0] - 2.0 * w[1][0] + w[0][0]).hypot(w[2][1] - 2.0 * w[1][1] + w[0][1])).fold(0.0, f64::max);
                (bend * degree * (degree - 1.0) / 8.0 / most).sqrt().ceil()
            }
            Sampling::Domain(..) => 1.0,
        }
    };
    // (`as`: what is no number is 0.)
    (n as usize).clamp(1, MAX_STEPS)
}

fn between(a: f64, b: f64, i: usize, n: usize) -> f64 { if i == n { b } else { a + (b - a) * i as f64 / n as f64 } }

fn floats(points: &[Vec<f64>]) -> Vec<f32> { points.iter().flatten().map(|&v| v as f32).collect() }

/// Draw a curve of these maps.
pub(super) fn curve(maps: &[Curve], sampling: Sampling, view: &View, is_culled: bool) -> Result<Vec<Draw>, u32> {
    let place = maps.iter().find(|m| matches!(m.ty.wrapping_sub(MAP1_COLOR_4), VERTEX_3 | VERTEX_4)).ok_or(NO_CURVE)?;
    let at = breaks(maps.iter().map(|m| &m.knots))?;
    let mut out = Vec::new();
    let most = (MAX_CELLS / at.len()).max(1);
    for w in at.windows(2) {
        let points = place.knots.bezier(&place.points, w[0], w[1]);
        if is_culled && view.is_outside(points.iter()) { continue; }
        for m in maps { out.push(Draw::Map1 { ty: m.ty, u: [w[0], w[1]], order: m.knots.order, points: floats(&m.knots.bezier(&m.points, w[0], w[1])) }); }
        let by = if let Sampling::Domain(u, _) = sampling { u } else { 0.0 };
        let n = steps(&points.iter().collect::<Vec<_>>(), w[1] - w[0], by, sampling, view).min(most);
        out.push(Draw::Begin(LINE_STRIP));
        out.extend((0..=n).map(|i| Draw::Eval1(between(w[0], w[1], i, n))));
        out.push(Draw::End);
    }
    Ok(out)
}

impl Surface {
    fn bezier(&self, u: [f64; 2], v: [f64; 2]) -> Vec<Vec<f64>> {
        let across = self.v.points();
        let rows: Vec<Vec<f64>> = self.u.near(u[0]).map(|i| self.v.bezier(&self.points[i * across..(i + 1) * across], v[0], v[1]).concat()).collect();
        let n = self.points[0].len();
        self.u.polar(&rows, u[0], u[1]).into_iter().flat_map(|r| r.chunks_exact(n).map(<[f64]>::to_vec).collect::<Vec<_>>()).collect()
    }
}

/// A trimming curve closed, in `u` and `v`.
pub(super) type Trim = Vec<[f64; 2]>;

/// Draw a surface of these maps, of which what is on the left of the
/// `trims` is left.
pub(super) fn surface(maps: &[Surface], trims: &[Trim], sampling: Sampling, view: &View, display: Display, is_culled: bool) -> Result<Vec<Draw>, u32> {
    let place = maps.iter().find(|m| matches!(m.ty.wrapping_sub(MAP2_COLOR_4), VERTEX_3 | VERTEX_4)).ok_or(NO_SURFACE)?;
    let (us, vs) = (breaks(maps.iter().map(|m| &m.u))?, breaks(maps.iter().map(|m| &m.v))?);
    let patches = (us.len() - 1).saturating_mul(vs.len() - 1);
    let work: usize = maps.iter().map(|m| { let (u, v) = (m.u.order, m.v.order); u * v * (u * u + v * v) / 2 }).sum();
    if patches > MAX_PATCHES || patches.saturating_mul(work) > MAX_WORK { return Err(TOO_MUCH); }
    let by = if let Sampling::Domain(u, v) = sampling { [u, v] } else { [0.0; 2] };
    // Patches side by side have as many steps, so that no gap opens.
    let (mut nu, mut nv) = (vec![1; us.len() - 1], vec![1; vs.len() - 1]);
    let mut is_seen = vec![false; nu.len() * nv.len()];
    for (i, u) in us.windows(2).enumerate() {
        for (j, v) in vs.windows(2).enumerate() {
            let points = place.bezier([u[0], u[1]], [v[0], v[1]]);
            if is_culled && view.is_outside(points.iter()) { continue; }
            is_seen[i * nv.len() + j] = true;
            let across = place.v.order;
            for row in points.chunks_exact(across) { nv[j] = nv[j].max(steps(&row.iter().collect::<Vec<_>>(), v[1] - v[0], by[1], sampling, view)); }
            for k in 0..across { nu[i] = nu[i].max(steps(&points.iter().skip(k).step_by(across).collect::<Vec<_>>(), u[1] - u[0], by[0], sampling, view)); }
        }
    }
    let looked_at = trims.iter().map(Vec::len).sum::<usize>();
    let is_much = |nu: &[usize], nv: &[usize]| {
        let cells = nu.iter().sum::<usize>() * nv.iter().sum::<usize>();
        cells > MAX_CELLS || cells.saturating_mul(looked_at) > MAX_TRIM_WORK
    };
    while is_much(&nu, &nv) {
        if nu.iter().chain(&nv).all(|&n| n == 1) { return Err(TOO_MUCH); }
        for n in nu.iter_mut().chain(&mut nv) { *n = n.div_ceil(2); }
    }
    let inside = if trims.is_empty() { None } else { Some(Inside::new(trims, [us[0], us[us.len() - 1]], [vs[0], vs[vs.len() - 1]])?) };
    let mut out = Vec::new();
    for (i, u) in us.windows(2).enumerate() {
        for (j, v) in vs.windows(2).enumerate() {
            if !is_seen[i * nv.len() + j] { continue; }
            for m in maps {
                out.push(Draw::Map2 { ty: m.ty, u: [u[0], u[1]], v: [v[0], v[1]], orders: [m.u.order, m.v.order], points: floats(&m.bezier([u[0], u[1]], [v[0], v[1]])) });
            }
            patch(&mut out, [u[0], u[1]], [v[0], v[1]], [nu[i], nv[j]], display, inside.as_ref())?;
        }
    }
    Ok(out)
}

/// Draw the patch of `u` and `v` in so many steps.
fn patch(out: &mut Vec<Draw>, u: [f64; 2], v: [f64; 2], n: [usize; 2], display: Display, inside: Option<&Inside>) -> Result<(), u32> {
    let (at_u, at_v) = (|i: usize| between(u[0], u[1], i, n[0]), |j: usize| between(v[0], v[1], j, n[1]));
    let mut draw = |mode: u32, points: &mut dyn Iterator<Item = (f64, f64)>| {
        out.push(Draw::Begin(mode));
        out.extend(points.map(|(u, v)| Draw::Eval2(u, v)));
        out.push(Draw::End);
    };
    // What no trimming curve crosses is drawn whole, or not at all.
    let inside = match inside.map(|i| i.within(u, v)).transpose()? {
        Some(i) if i.0.is_empty() => return Ok(()),
        i => i.filter(|i| !i.is_all_of(u, v)),
    };
    let Some(inside) = inside else {
        match display {
            // Each facet turns left as `u` and `v` do.
            Display::Fill => for j in 0..n[1] { draw(QUAD_STRIP, &mut (0..=n[0]).flat_map(|i| [(at_u(i), at_v(j + 1)), (at_u(i), at_v(j))])); },
            _ => {
                let is_line = |i: usize, n: usize| display == Display::Polygons || i == 0 || i == n;
                for j in (0..=n[1]).filter(|&j| is_line(j, n[1])) { draw(LINE_STRIP, &mut (0..=n[0]).map(|i| (at_u(i), at_v(j)))); }
                for i in (0..=n[0]).filter(|&i| is_line(i, n[0])) { draw(LINE_STRIP, &mut (0..=n[1]).map(|j| (at_u(i), at_v(j)))); }
            }
        }
        return Ok(());
    };
    if display == Display::Patches {
        for l in &inside.0 { draw(LINE_LOOP, &mut l.iter().map(|p| (p[0], p[1]))); }
        return Ok(());
    }
    for j in 0..n[1] {
        let v = [at_v(j), at_v(j + 1)];
        let row = inside.within(u, v)?;
        if row.0.is_empty() { continue; }
        let mut facets = Vec::new();
        for i in 0..n[0] {
            let u = [at_u(i), at_u(i + 1)];
            if display == Display::Fill { facets.extend(row.facets(u, v)?); } else {
                for l in row.within(u, v)?.0 { draw(LINE_LOOP, &mut l.iter().map(|p| (p[0], p[1]))); }
            }
        }
        if !facets.is_empty() { draw(TRIANGLES, &mut facets.iter().map(|p| (p[0], p[1]))); }
    }
    Ok(())
}

/// Twice what a trimming curve goes round, below 0 when it turns right.
fn area(t: &Trim) -> f64 {
    let from = t.first().copied().unwrap_or_default();
    t.windows(2).map(|w| (w[0][0] - from[0]) * (w[1][1] - from[1]) - (w[0][1] - from[1]) * (w[1][0] - from[0])).sum()
}

/// What the trimming curves leave: outlines with it on their left.
struct Inside(Vec<Trim>);

impl Inside {
    fn new(trims: &[Trim], u: [f64; 2], v: [f64; 2]) -> Result<Inside, u32> {
        let mut all = trims.to_vec();
        // The outer one turning right cuts a hole into the whole surface.
        let largest = trims.iter().map(area).max_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap_or(0.0);
        if largest < 0.0 { all.push(rectangle(u, v)); }
        outlines(&all, Rule::Positive).map(Inside)
    }

    /// The part of it in a rectangle.
    fn within(&self, u: [f64; 2], v: [f64; 2]) -> Result<Inside, u32> {
        if self.0.is_empty() { return Ok(Inside(Vec::new())); }
        let mut all = outlines(&self.with(u, v), Rule::AbsGeqTwo)?;
        // (A crossing is rounded: what is thinner than that is nothing.)
        let least = (u[1] - u[0]) * (v[1] - v[0]) * 1e-7;
        all.retain(|l| area(l).abs() / 2.0 > least);
        Ok(Inside(all))
    }

    /// Whether it is all of this rectangle.
    fn is_all_of(&self, u: [f64; 2], v: [f64; 2]) -> bool {
        // (Corners in one place are made one, as near as the grid is fine.)
        let is_near = |p: &[f64; 2], q: &[f64; 2]| (p[0] - q[0]).abs() <= (u[1] - u[0]) * 1e-6 && (p[1] - q[1]).abs() <= (v[1] - v[0]) * 1e-6;
        let [one] = &self.0[..] else { return false };
        let corners = rectangle(u, v);
        one.iter().all(|p| corners.iter().any(|q| is_near(p, q))) && corners.iter().all(|q| one.iter().any(|p| is_near(p, q)))
    }

    /// That part in triangles, corner by corner.
    fn facets(&self, u: [f64; 2], v: [f64; 2]) -> Result<Vec<[f64; 2]>, u32> {
        let (corners, t) = tessellated(&self.with(u, v), Rule::AbsGeqTwo, false)?;
        Ok(t.triangles.iter().flatten().map(|c| corners[c.0]).collect())
    }

    /// (Each goes round once, so where both do is inside both.)
    fn with(&self, u: [f64; 2], v: [f64; 2]) -> Vec<Trim> { self.0.iter().cloned().chain([rectangle(u, v)]).collect() }
}

fn rectangle(u: [f64; 2], v: [f64; 2]) -> Trim { vec![[u[0], v[0]], [u[1], v[0]], [u[1], v[1]], [u[0], v[1]]] }

fn outlines(contours: &[Trim], rule: Rule) -> Result<Vec<Trim>, u32> {
    let (corners, t) = tessellated(contours, rule, true)?;
    Ok(t.loops.iter().map(|l| l.iter().map(|&c| corners[c]).collect()).collect())
}

fn tessellated(contours: &[Trim], rule: Rule, is_outline: bool) -> Result<(Vec<[f64; 2]>, glu_tess::Tessellated), u32> {
    let mut corners: Vec<V3> = contours.iter().flatten().map(|p| [p[0], p[1], 0.0]).collect();
    let mut n = 0;
    let numbers: Vec<Vec<usize>> = contours.iter().map(|c| { n += c.len(); (n - c.len()..n).collect() }).collect();
    let t = glu_tess::tessellate(&corners, &numbers, [0.0, 0.0, 1.0], rule, 0.0, is_outline).map_err(|_| BAD_TRIM)?;
    corners.extend(t.made.iter().map(|m| m.at));
    Ok((corners.iter().map(|c| [c[0], c[1]]).collect(), t))
}

/// The steps of a trimming curve between two knots.
const TRIM_STEPS: usize = 16;

/// The points of a trimming curve, of two values or three (the last its
/// weight).
pub(super) fn trim_points(knots: &Knots, points: &[Vec<f64>]) -> Result<Trim, u32> {
    let mut out = Vec::new();
    let n = if knots.order == 2 { 1 } else { TRIM_STEPS };
    let at = breaks([knots].into_iter())?;
    if at.len() * n > MAX_TRIM_POINTS { return Err(BAD_TRIM); }
    for w in at.windows(2) {
        let bezier = knots.bezier(points, w[0], w[1]);
        for i in 0..=n {
            let t = i as f64 / n as f64;
            let mut p = bezier.clone();
            while p.len() > 1 { p = p.windows(2).map(|w| w[0].iter().zip(&w[1]).map(|(a, b)| a + (b - a) * t).collect()).collect(); }
            out.push(flat(&p[0]).ok_or(BAD_TRIM)?);
        }
    }
    Ok(out)
}

/// A point of two values, or of three with its weight.
pub(super) fn flat(p: &[f64]) -> Option<[f64; 2]> {
    let w = p.get(2).copied().unwrap_or(1.0);
    let at = [p[0] / w, p[1] / w];
    at.iter().all(|v| v.is_finite()).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PELS: View = View { whole: [0.02, 0.0, 0.0, 0.0, 0.0, 0.02, 0.0, 0.0, 0.0, 0.0, 0.02, 0.0, 0.0, 0.0, 0.0, 1.0], size: [100.0, 100.0] };
    const VERTEX_1D: u32 = MAP1_COLOR_4 + VERTEX_3;
    const VERTEX_2D: u32 = MAP2_COLOR_4 + VERTEX_3;

    fn evaluated(points: &[Vec<f64>], t: f64) -> Vec<f64> {
        let mut p = points.to_vec();
        while p.len() > 1 { p = p.windows(2).map(|w| w[0].iter().zip(&w[1]).map(|(a, b)| a + (b - a) * t).collect()).collect(); }
        p.remove(0)
    }

    #[test]
    fn a_circle_of_nurbs_is_round() {
        // Of nine points with weights, in four quarters.
        let r = std::f64::consts::FRAC_1_SQRT_2;
        let knots = Knots::new(3, &[0.0, 0.0, 0.0, 0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 1.0, 1.0, 1.0]).unwrap();
        let points: Vec<Vec<f64>> = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1), (1, 0)].iter().enumerate().map(|(i, &(x, y))| {
            let w = if i % 2 == 0 { 1.0 } else { r };
            vec![f64::from(x) * w, f64::from(y) * w, w]
        }).collect();
        assert_eq!(knots.points(), points.len());
        let round = trim_points(&knots, &points).unwrap();
        assert_eq!(round.len(), 4 * (TRIM_STEPS + 1));
        for p in &round { assert!((p[0].hypot(p[1]) - 1.0).abs() < 1e-9, "{p:?}"); }
        assert!((round[17][0]).abs() < 1e-9 && round[8][0] > 0.5 && round[8][1] > 0.5);
    }

    /// A flat surface over 0..`n - 1` both ways, of order 2.
    fn flat_surface(n: usize) -> Surface {
        let at: Vec<f32> = [0.0].into_iter().chain((0..n).map(|i| i as f32)).chain([(n - 1) as f32]).collect();
        let points = (0..n * n).map(|i| vec![(i / n) as f64, (i % n) as f64, 0.0]).collect();
        Surface { ty: VERTEX_2D, u: Knots::new(2, &at).unwrap(), v: Knots::new(2, &at).unwrap(), points }
    }

    /// Of many patches those a trimming curve crosses are cut, and those
    /// outside left out.
    #[test]
    fn only_patches_a_curve_crosses_are_cut() {
        let all = [flat_surface(11)];
        let modes = |trims: &[Trim]| {
            let drawn = surface(&all, trims, Sampling::Domain(2.0, 2.0), &PELS, Display::Fill, false).unwrap();
            let count = |mode| drawn.iter().filter(|d| **d == Draw::Begin(mode)).count();
            (count(QUAD_STRIP), count(TRIANGLES))
        };
        assert_eq!(modes(&[]), (200, 0));
        // 3.5 to 7.5 each way: 9 patches whole, 16 cut in two rows each,
        // but those at an end with one row outside.
        let (whole, cut) = modes(&[rectangle([3.5, 7.5], [3.5, 7.5])]);
        assert_eq!(whole, 18);
        assert_eq!(cut, 2 * 6 + 2 * 5);
    }

    /// What would take hours is refused at once.
    #[test]
    fn surfaces_past_all_measure_are_refused() {
        let (long, short) = ((0..1 << 16).map(|i| i as f32).collect::<Vec<_>>(), [0.0, 0.0, 65535.0, 65535.0]);
        let map = |ty, u: &[f32], v: &[f32]| {
            let (u, v) = (Knots::new(2, u).unwrap(), Knots::new(2, v).unwrap());
            let points = vec![vec![0.0; 4]; u.points() * v.points()];
            Surface { ty, u, v, points }
        };
        let maps = [map(VERTEX_2D, &long, &short), map(MAP2_COLOR_4, &short, &long)];
        let draw = |maps: &[Surface], trims: &[Trim]| surface(maps, trims, Sampling::Path(50.0), &PELS, Display::Fill, false);
        assert_eq!(draw(&maps, &[]), Err(TOO_MUCH));
        let circle: Trim = (0..40_000).map(|i| f64::from(i) / 40_000.0 * std::f64::consts::TAU).map(|a| [50.0 + a.cos(), 50.0 + a.sin()]).collect();
        assert_eq!(draw(&[flat_surface(101)], &[circle]), Err(TOO_MUCH));
        // One long strip is drawn, from the points near each patch alone.
        assert!(draw(&maps[..1], &[]).is_ok_and(|d| d.len() > 1 << 16));
    }

    /// Knots in between change nothing: the pieces together are the curve
    /// de Boor's algorithm gives.
    #[test]
    fn a_spline_is_its_bezier_curves() {
        let knots = Knots::new(4, &[0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0]).unwrap();
        let points: Vec<Vec<f64>> = [1.0, 5.0, -2.0, 4.0, 0.0, 7.0, 3.0, 2.0].map(|v| vec![v]).to_vec();
        assert_eq!((knots.points(), knots.range()), (8, (0.0, 4.0)));
        // Cox and de Boor's basis, by its definition.
        fn basis(k: &[f64], i: usize, order: usize, t: f64) -> f64 {
            if order == 1 { return f64::from(u8::from(k[i] <= t && t < k[i + 1])); }
            let part = |a: f64, b: f64| if b == 0.0 { 0.0 } else { a / b };
            part(t - k[i], k[i + order - 1] - k[i]) * basis(k, i, order - 1, t) + part(k[i + order] - t, k[i + order] - k[i + 1]) * basis(k, i + 1, order - 1, t)
        }
        let at = breaks([&knots].into_iter()).unwrap();
        assert_eq!(at, [0.0, 1.0, 2.0, 3.0, 4.0]);
        for w in at.windows(2) {
            let b = knots.bezier(&points, w[0], w[1]);
            for i in 0..10 {
                let t = f64::from(i) / 10.0;
                let want: f64 = (0..8).map(|i| points[i][0] * basis(&knots.at, i, 4, w[0] + (w[1] - w[0]) * t)).sum();
                assert!((evaluated(&b, t)[0] - want).abs() < 1e-9, "at {}", w[0] + t);
            }
        }
    }

    #[test]
    fn wrong_knots_have_their_errors() {
        let of = |order, k: &[f32]| Knots::new(order, k).unwrap_err();
        assert_eq!([of(1, &[0.0; 9]), of(25, &[0.0; 60]), of(4, &[0.0; 7]), of(2, &[0.0, 1.0, 0.0, 1.0]), of(2, &[0.0, 1.0, 1.0, 1.0, 2.0])],
                   [UNSUPPORTED_ORDER, UNSUPPORTED_ORDER, TOO_FEW_KNOTS, DECREASING_KNOTS, REPEATED_KNOT]);
        assert_eq!(of(2, &[0.0, f32::NAN, 1.0, 1.0]), DECREASING_KNOTS);
        assert_eq!(of(2, &[0.0, 1.0, 1.0, 2.0]), EMPTY_RANGE);
        for e in ERROR_1..=100_287 { assert!(error_text(e).is_some()); }
        assert!(error_text(100_288).is_none() && error_text(100_250).is_none());
    }

    #[test]
    fn a_curve_has_as_many_steps_as_it_is_long() {
        let line = Curve { ty: VERTEX_1D, knots: Knots::new(2, &[0.0, 0.0, 1.0, 1.0]).unwrap(), points: vec![vec![0.0, 0.0, 0.0], vec![50.0, 0.0, 0.0]] };
        // 50 pels long: 0.02 a unit, 100 pels the whole.
        let n = |sampling| curve(std::slice::from_ref(&line), sampling, &PELS, false).unwrap().iter().filter(|d| matches!(d, Draw::Eval1(_))).count();
        assert_eq!([n(Sampling::Path(50.0)), n(Sampling::Path(5.0)), n(Sampling::Error(0.5)), n(Sampling::Domain(7.0, 1.0)), n(Sampling::Path(0.0))], [2, 11, 2, 8, MAX_STEPS + 1]);
        let away = Curve { points: vec![vec![60.0, 0.0, 0.0], vec![90.0, 0.0, 0.0]], ..line.clone() };
        assert!(curve(std::slice::from_ref(&away), Sampling::Path(50.0), &PELS, true).unwrap().is_empty());
        assert_eq!(curve(std::slice::from_ref(&away), Sampling::Path(50.0), &PELS, false).unwrap().len(), 5);
        assert_eq!(curve(&[], Sampling::Path(50.0), &PELS, false), Err(NO_CURVE));
    }

    fn plane() -> Surface {
        let knots = Knots::new(2, &[0.0, 0.0, 1.0, 2.0, 2.0]).unwrap();
        let points = (0..3).flat_map(|i| (0..3).map(move |j| vec![f64::from(i) * 10.0, f64::from(j) * 10.0, 0.0])).collect();
        Surface { ty: VERTEX_2D, u: knots.clone(), v: knots, points }
    }

    /// The area drawn, in `u` and `v`; each facet turns left.
    fn covered(all: &[Draw]) -> f64 {
        let (mut sum, mut mode, mut p) = (0.0, 0, Vec::new());
        for d in all {
            match d {
                Draw::Begin(m) => (mode, p) = (*m, Vec::new()),
                Draw::Eval2(u, v) => {
                    p.push([*u, *v]);
                    let facet: Vec<[f64; 2]> = match (mode, p.len()) {
                        (TRIANGLES, 3) => std::mem::take(&mut p),
                        (QUAD_STRIP, 4) => { let q = vec![p[0], p[1], p[3], p[2]]; p.drain(..2); q }
                        _ => continue,
                    };
                    let one: f64 = (0..facet.len()).map(|i| { let (a, b) = (facet[i], facet[(i + 1) % facet.len()]); a[0] * b[1] - a[1] * b[0] }).sum::<f64>() / 2.0;
                    assert!(one > -1e-9, "{facet:?}");
                    sum += one;
                }
                _ => {}
            }
        }
        sum
    }

    #[test]
    fn a_surface_is_trimmed() {
        let draw = |trims: &[Trim], display| surface(&[plane()], trims, Sampling::Domain(4.0, 3.0), &PELS, display, false).unwrap();
        let whole = draw(&[], Display::Fill);
        assert_eq!(whole.iter().filter(|d| matches!(d, Draw::Map2 { .. })).count(), 4);
        assert!((covered(&whole) - 4.0).abs() < 1e-9);
        let Draw::Map2 { u, v, orders, points, .. } = &whole[0] else { panic!("a map first") };
        assert_eq!((*u, *v, *orders, &points[..6]), ([0.0, 1.0], [0.0, 1.0], [2, 2], &[0.0, 0.0, 0.0, 0.0, 10.0, 0.0][..]), "v runs first");

        let outer: Trim = vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]];
        let hole: Trim = vec![[0.5, 0.5], [0.5, 1.5], [1.5, 1.5], [1.5, 0.5]];
        assert!((covered(&draw(&[outer, hole.clone()], Display::Fill)) - 3.0).abs() < 1e-6);
        assert!((covered(&draw(std::slice::from_ref(&hole), Display::Fill)) - 3.0).abs() < 1e-6, "a hole in the whole");
        let turned: Trim = hole.iter().rev().copied().collect();
        assert!((covered(&draw(std::slice::from_ref(&turned), Display::Fill)) - 1.0).abs() < 1e-6, "what is in it");
        let loops = |display| draw(std::slice::from_ref(&turned), display).iter().filter(|d| **d == Draw::Begin(LINE_LOOP)).count();
        assert_eq!([loops(Display::Patches), loops(Display::Polygons)], [4, 16]);
        let strips = |display| draw(&[], display).iter().filter(|d| **d == Draw::Begin(LINE_STRIP)).count();
        assert_eq!([strips(Display::Patches), strips(Display::Polygons)], [16, 4 * (5 + 4)]);
    }
}
