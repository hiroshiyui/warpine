// SPDX-License-Identifier: GPL-3.0-or-later
//
// Polygons into triangles, for GLU's tessellator (ADR-0217): of any number
// of contours, crossing each other and themselves, with what is inside told
// by how often they go round it.
//
// The corners are rounded to a grid of whole numbers, on which every
// question ("on which side?") has an exact answer, so no polygon can lead
// astray. Edges are cut where they meet, until none crosses another. A line
// that sweeps over them from left to right then finds which edges have the
// inside on one side only, and a second one makes the triangles: for each
// stretch of the line that is inside it keeps the chain of corners not yet
// covered, none of which sticks out.

use std::collections::{HashMap, HashSet};

pub(super) type V3 = [f64; 3];

/// Corners lie at -HALF to HALF, so that a turn fits an `i64`.
const HALF: f64 = (1u64 << 29) as f64;
/// How often edges are cut anew before a polygon is given up: a cut is
/// rounded, which may make an edge cross another.
const MAX_ROUNDS: usize = 64;
/// The most pairs of edges looked at.
const MAX_PAIRS: u64 = 1 << 31;
/// The most places edges are cut at, each of which takes memory.
const MAX_CUTS: usize = 1 << 20;

type At = (i64, i64);

/// Above 0 when `a`, `b`, `c` turn left.
fn turn(a: At, b: At, c: At) -> i64 { ((b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)).signum() }

/// Where the line from `a` to `b` meets that through `c` and `d`, which
/// they are on either side of: rounded to the grid, and to it alone.
fn meeting(a: At, b: At, c: At, d: At) -> At {
    let wide = |p: At| (i128::from(p.0), i128::from(p.1));
    let (a, b, c, d) = (wide(a), wide(b), wide(c), wide(d));
    let area = |p: (i128, i128)| (d.0 - c.0) * (p.1 - c.1) - (d.1 - c.1) * (p.0 - c.0);
    // (Of both signs, so that their difference is not 0; below 2^63, and
    // below 2^95 by a side.)
    let (sa, sb) = (area(a), area(b));
    let (part, whole) = if sa > sb { (sa, sa - sb) } else { (-sa, sb - sa) };
    let along = |from: i128, to: i128| (from + (2 * (to - from) * part + whole).div_euclid(2 * whole)) as i64;
    (along(a.0, b.0), along(a.1, b.1))
}

/// How many times round is inside (`GLU_TESS_WINDING_RULE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Rule { Odd, NonZero, Positive, Negative, AbsGeqTwo }

impl Rule {
    fn is_inside(self, winding: i64) -> bool {
        match self {
            Rule::Odd => winding & 1 != 0,
            Rule::NonZero => winding != 0,
            Rule::Positive => winding > 0,
            Rule::Negative => winding < 0,
            Rule::AbsGeqTwo => winding.abs() >= 2,
        }
    }
}

/// A corner that is not one of the program's: made of up to four others, by
/// these parts. `is_needed`: where edges cross; else the first would do.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Made { pub at: V3, pub of: [Option<usize>; 4], pub parts: [f32; 4], pub is_needed: bool }

/// What a polygon became. A corner below the number of those given is one
/// of them, the others are `made`, each only of ones before it.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Tessellated {
    pub made: Vec<Made>,
    /// Triangles that turn left seen from the normal's tip, each corner with
    /// whether the edge from it to the next is one of the outline's.
    pub triangles: Vec<[(usize, bool); 3]>,
    /// The outlines, with the inside on their left.
    pub loops: Vec<Vec<usize>>,
}

/// It has too many edges, or they cannot be told apart.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct TooMuch;

struct Edge { ends: [usize; 2], /** Of the ends as they were given. */ whole: [usize; 2] }

struct Grid {
    nodes: Vec<At>,
    /// The corner at each node.
    corner: Vec<usize>,
    of: HashMap<At, usize>,
}

fn sub(a: V3, b: V3) -> V3 { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn cross(a: V3, b: V3) -> V3 { [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]] }
fn dot(a: V3, b: V3) -> f64 { a.iter().zip(b).map(|(a, b)| a * b).sum() }
fn longest(v: V3) -> usize { (0..3).max_by(|&a, &b| v[a].abs().total_cmp(&v[b].abs())).unwrap_or(0) }

/// The normal of the plane the corners are nearly in, seen from whose tip
/// the contours together turn left.
fn normal_of(corners: &[V3], contours: &[Vec<usize>]) -> V3 {
    let all = || contours.iter().flatten().map(|&i| corners[i]);
    let extent = |axis: usize| -> Option<(V3, V3)> {
        let by = |a: &V3, b: &V3| a[axis].total_cmp(&b[axis]);
        Some((all().min_by(by)?, all().max_by(by)?))
    };
    let widest = (0..3).filter_map(|i| extent(i).map(|(a, b)| (b[i] - a[i], a, b))).max_by(|a, b| a.0.total_cmp(&b.0));
    let Some((size, a, b)) = widest.filter(|w| w.0 > 0.0) else { return [0.0, 0.0, 1.0] };
    // (By its size, so that no product is too large or too small.)
    let part = |c: V3| sub(c, a).map(|v| v / size);
    let n = all().map(|c| cross(part(b), part(c))).max_by(|a, b| dot(*a, *a).total_cmp(&dot(*b, *b))).unwrap_or_default();
    if dot(n, n) == 0.0 { return [0.0, 0.0, 1.0]; }
    let area: f64 = contours.iter().filter(|c| !c.is_empty()).map(|c| {
        let first = part(corners[c[0]]);
        c.windows(2).map(|w| dot(n, cross(sub(part(corners[w[0]]), first), sub(part(corners[w[1]]), first)))).sum::<f64>()
    }).sum();
    if area < 0.0 { n.map(|v| -v) } else { n }
}

impl Grid {
    fn at(&self, corner: usize, node_of: &[usize]) -> At { self.nodes[node_of[corner]] }
}

/// Tessellate `contours`, each the numbers of its `corners`. A `normal` of
/// no length is found out. Corners nearer than `tolerance` (a part of the
/// polygon's size) may become one.
pub(super) fn tessellate(corners: &[V3], contours: &[Vec<usize>], normal: V3, rule: Rule, tolerance: f64, is_outline: bool) -> Result<Tessellated, TooMuch> {
    let normal = if normal.iter().all(|v| v.is_finite()) && normal != [0.0; 3] { normal } else { normal_of(corners, contours) };
    // Seen along the axis the normal is nearest to, turned as it is.
    let axis = longest(normal);
    let (x, y) = ((axis + 1) % 3, (axis + 2) % 3);
    let sign = if normal[axis] < 0.0 { -1.0 } else { 1.0 };
    let flat = |v: V3| (v[x], v[y] * sign);
    let (mut low, mut high) = ((f64::MAX, f64::MAX), (f64::MIN, f64::MIN));
    for &i in contours.iter().flatten() {
        let (px, py) = flat(corners[i]);
        low = (low.0.min(px), low.1.min(py));
        high = (high.0.max(px), high.1.max(py));
    }
    let size = (high.0 - low.0).max(high.1 - low.1);
    if !(size > 0.0 && size.is_finite()) { return Ok(Tessellated::default()); }
    // (A tolerance makes the grid coarser.)
    let step = if tolerance > 0.0 { (2.0 * HALF * tolerance.min(0.5)).max(1.0) } else { 1.0 };
    let on_grid = |v: f64, low: f64| ((((v - low) / size * 2.0 - 1.0) * HALF / step).round() * step) as i64;

    let mut out = Tessellated::default();
    let mut grid = Grid { nodes: Vec::new(), corner: Vec::new(), of: HashMap::new() };
    let mut node_of = vec![usize::MAX; corners.len()];
    for &i in contours.iter().flatten() {
        if node_of[i] != usize::MAX { continue; }
        let (px, py) = flat(corners[i]);
        let at = (on_grid(px, low.0), on_grid(py, low.1));
        node_of[i] = *grid.of.entry(at).or_insert(grid.nodes.len());
        let node = node_of[i];
        if node == grid.nodes.len() {
            grid.nodes.push(at);
            grid.corner.push(i);
        } else {
            // Two corners in one place become one.
            let was = grid.corner[node];
            let there = if was < corners.len() { corners[was] } else { out.made[was - corners.len()].at };
            grid.corner[node] = corners.len() + out.made.len();
            let at = std::array::from_fn(|k| (there[k] + corners[i][k]) / 2.0);
            out.made.push(Made { at, of: [Some(was), Some(i), None, None], parts: [0.5, 0.5, 0.0, 0.0], is_needed: false });
        }
    }
    let mut edges = Vec::new();
    for c in contours {
        for (i, &from) in c.iter().enumerate() {
            let whole = [from, c[(i + 1) % c.len()]];
            let ends = whole.map(|c| node_of[c]);
            if ends[0] != ends[1] { edges.push(Edge { ends, whole }); }
        }
    }
    cut(&mut grid, &mut edges, corners, &node_of, &mut out.made)?;

    // Edges in one place count together, from left to right.
    let mut windings: HashMap<[usize; 2], i64> = HashMap::new();
    for e in &edges {
        let [a, b] = e.ends;
        if grid.nodes[a] < grid.nodes[b] { *windings.entry([a, b]).or_default() += 1 } else { *windings.entry([b, a]).or_default() -= 1 }
    }
    windings.retain(|_, w| *w != 0);
    let all: Vec<[usize; 2]> = windings.keys().copied().collect();
    let mut outline: Vec<([usize; 2], bool)> = Vec::new();
    let mut above = vec![0i64; all.len()];
    sweep(&grid.nodes, &all, |_, below, _, started, status| {
        let mut w = if below == 0 { 0 } else { above[status[below - 1]] };
        for &e in started {
            let was = w;
            w += windings[&all[e]];
            above[e] = w;
            if rule.is_inside(was) != rule.is_inside(w) { outline.push((all[e], rule.is_inside(w))); }
        }
        Some(())
    }).ok_or(TooMuch)?;

    if is_outline { out.loops = loops(&grid, &outline) } else { out.triangles = triangles(&grid, &outline).ok_or(TooMuch)? }
    let mut is_used = vec![false; corners.len() + out.made.len()];
    for &c in out.loops.iter().flatten() { is_used[c] = true; }
    for t in &out.triangles { for c in t { is_used[c.0] = true; } }
    renumber(&mut out, is_used, corners.len());
    Ok(out)
}

/// Leave out the corners made for nothing.
fn renumber(out: &mut Tessellated, mut is_used: Vec<bool>, given: usize) {
    for i in (0..out.made.len()).rev() {
        if is_used[given + i] { for c in out.made[i].of.into_iter().flatten() { is_used[c] = true; } }
    }
    let mut to: Vec<usize> = (0..given).collect();
    let mut n = given;
    for &u in &is_used[given..] {
        to.push(n);
        n += usize::from(u);
    }
    let mut i = given;
    out.made.retain_mut(|m| {
        for c in m.of.iter_mut().flatten() { *c = to[*c]; }
        i += 1;
        is_used[i - 1]
    });
    for c in out.loops.iter_mut().flatten() { *c = to[*c]; }
    for c in out.triangles.iter_mut().flatten() { c.0 = to[c.0]; }
}

/// Cut the edges where they meet, until they do so at their ends only.
fn cut(grid: &mut Grid, edges: &mut Vec<Edge>, corners: &[V3], node_of: &[usize], made: &mut Vec<Made>) -> Result<(), TooMuch> {
    let (mut pairs, mut cuts) = (0u64, 0);
    let mut is_new = vec![true; edges.len()];
    for _ in 0..MAX_ROUNDS {
        let bounds: Vec<(At, At)> = edges.iter().map(|e| {
            let [a, b] = e.ends.map(|n| grid.nodes[n]);
            ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1)))
        }).collect();
        let mut order: Vec<usize> = (0..edges.len()).collect();
        order.sort_unstable_by_key(|&e| bounds[e].0);
        // The nodes on each edge that are not its ends.
        let mut on: Vec<Vec<usize>> = vec![Vec::new(); edges.len()];
        let mut open: Vec<usize> = Vec::new();
        for &e in &order {
            open.retain(|&f| bounds[f].1.0 >= bounds[e].0.0);
            pairs += open.len() as u64;
            if pairs > MAX_PAIRS { return Err(TooMuch); }
            for &f in &open {
                if !is_new[e] && !is_new[f] || bounds[f].1.1 < bounds[e].0.1 || bounds[f].0.1 > bounds[e].1.1 { continue; }
                let was = on[e].len() + on[f].len();
                meet(grid, edges, [e, f], corners, node_of, made, &mut on);
                cuts += on[e].len() + on[f].len() - was;
                if cuts > MAX_CUTS { return Err(TooMuch); }
            }
            open.push(e);
        }
        if on.iter().all(Vec::is_empty) { return Ok(()); }
        let (mut cut, mut cut_new) = (Vec::with_capacity(edges.len()), Vec::new());
        for (e, mut nodes) in std::mem::take(edges).into_iter().zip(on) {
            let new = !nodes.is_empty();
            let from = grid.nodes[e.ends[0]];
            let far = |n: usize| { let at = grid.nodes[n]; (at.0 - from.0).abs() + (at.1 - from.1).abs() };
            nodes.sort_unstable_by_key(|&n| (far(n), n));
            nodes.dedup();
            let mut last = e.ends[0];
            for n in nodes.into_iter().chain([e.ends[1]]) {
                if n != last {
                    cut.push(Edge { ends: [last, n], whole: e.whole });
                    cut_new.push(new);
                }
                last = n;
            }
        }
        (*edges, is_new) = (cut, cut_new);
    }
    Err(TooMuch)
}

/// Note where the edges `pair` have to be cut for each other.
fn meet(grid: &mut Grid, edges: &[Edge], pair: [usize; 2], corners: &[V3], node_of: &[usize], made: &mut Vec<Made>, on: &mut [Vec<usize>]) {
    let [e, f] = pair.map(|i| &edges[i]);
    let ([a, b], [c, d]) = (e.ends.map(|n| grid.nodes[n]), f.ends.map(|n| grid.nodes[n]));
    let sides = [turn(a, b, c), turn(a, b, d), turn(c, d, a), turn(c, d, b)];
    if sides[0] * sides[1] < 0 && sides[2] * sides[3] < 0 {
        let at = meeting(a, b, c, d);
        let node = *grid.of.entry(at).or_insert(grid.nodes.len());
        if node == grid.nodes.len() {
            grid.nodes.push(at);
            grid.corner.push(corners.len() + made.len());
            // Made of the edges' ends as they were given: half of each edge.
            let part = |whole: [usize; 2]| {
                let ends = whole.map(|c| grid.at(c, node_of));
                let far = |p: At| ((at.0 - p.0) as f64).hypot((at.1 - p.1) as f64);
                let (to_a, to_b) = (far(ends[0]), far(ends[1]));
                if to_a + to_b == 0.0 { [0.25; 2] } else { [0.5 * to_b / (to_a + to_b), 0.5 * to_a / (to_a + to_b)] }
            };
            let ends = [e.whole[0], e.whole[1], f.whole[0], f.whole[1]];
            let parts = [part(e.whole), part(f.whole)].concat();
            let at = std::array::from_fn(|k| ends.iter().zip(&parts).map(|(&c, p)| corners[c][k] * p).sum());
            made.push(Made { at, of: ends.map(|c| Some(grid.corner[node_of[c]])), parts: std::array::from_fn(|i| parts[i] as f32), is_needed: true });
        }
        for i in pair { if !edges[i].ends.contains(&node) { on[i].push(node); } }
        return;
    }
    // An end of one on the other.
    let is_between = |p: At, a: At, b: At| (a.0.min(b.0)..=a.0.max(b.0)).contains(&p.0) && (a.1.min(b.1)..=a.1.max(b.1)).contains(&p.1);
    for (side, n, i) in [(sides[0], f.ends[0], 0), (sides[1], f.ends[1], 0), (sides[2], e.ends[0], 1), (sides[3], e.ends[1], 1)] {
        let (from, to) = if i == 0 { (a, b) } else { (c, d) };
        if side == 0 && !edges[pair[i]].ends.contains(&n) && is_between(grid.nodes[n], from, to) { on[pair[i]].push(n); }
    }
}

/// Go over `edges`, which meet at their ends only and go from left to
/// right, node by node: `visit(node, place, ended, started, status)` hears
/// which edges end there and which begin, each from below, and at which
/// place of the line's `status`, from which the ended ones are gone already
/// and which the started ones are not in yet. `None`: it said so, or the
/// edges do cross.
fn sweep(nodes: &[At], edges: &[[usize; 2]], mut visit: impl FnMut(usize, usize, &[usize], &[usize], &[usize]) -> Option<()>) -> Option<()> {
    let mut starts: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut ends: HashMap<usize, usize> = HashMap::new();
    for (i, e) in edges.iter().enumerate() {
        starts.entry(e[0]).or_default().push(i);
        *ends.entry(e[1]).or_default() += 1;
    }
    let mut order: Vec<usize> = starts.keys().chain(ends.keys()).copied().collect();
    order.sort_unstable_by_key(|&n| (nodes[n], n));
    order.dedup();
    let mut status: Vec<usize> = Vec::new();
    for n in order {
        let p = nodes[n];
        // Those below, which leave it on their left.
        let side = |e: usize| turn(nodes[edges[e][0]], nodes[edges[e][1]], p);
        let below = status.partition_point(|&e| side(e) > 0);
        let through = status[below..].iter().take_while(|&&e| side(e) == 0).count();
        let ended: Vec<usize> = status.drain(below..below + through).collect();
        if through != ends.get(&n).copied().unwrap_or(0) || ended.iter().any(|&e| edges[e][1] != n) { return None; }
        let mut started = starts.remove(&n).unwrap_or_default();
        started.sort_by(|&a, &b| turn(p, nodes[edges[b][1]], nodes[edges[a][1]]).cmp(&0));
        visit(n, below, &ended, &started, &status)?;
        status.splice(below..below, started);
    }
    status.is_empty().then_some(())
}

/// The triangles of the inside of `outline`: edges from left to right, each
/// with whether the inside is above it.
fn triangles(grid: &Grid, outline: &[([usize; 2], bool)]) -> Option<Vec<[(usize, bool); 3]>> {
    let edges: Vec<[usize; 2]> = outline.iter().map(|e| e.0).collect();
    let is_outline: HashSet<[usize; 2]> = edges.iter().flat_map(|&[a, b]| [[a, b], [b, a]]).collect();
    let at = |n: usize| grid.nodes[n];
    let mut out: Vec<[(usize, bool); 3]> = Vec::new();
    let mut add = |a: usize, b: usize, c: usize| out.push([(a, b), (b, c), (c, a)].map(|(n, next)| (grid.corner[n], is_outline.contains(&[n, next]))));
    // The chain of each stretch inside, from the edge below it to the one
    // above, kept by the former.
    let mut chains: HashMap<usize, Vec<usize>> = HashMap::new();
    sweep(&grid.nodes, &edges, |p, place, ended, started, status| {
        // The stretch the node is in or beside, below and above.
        let is_in = |i: usize| i % 2 == 1;
        let (mut below, mut above) = (None, None);
        if ended.is_empty() {
            if is_in(place) {
                let chain = chains.remove(&status[place - 1])?;
                // The chain's rightmost corner is in sight.
                let last = (0..chain.len()).max_by_key(|&i| (at(chain[i]), i))?;
                below = Some(chain[..=last].to_vec());
                above = Some(chain[last..].to_vec());
            }
        } else {
            if is_in(place) { below = Some(chains.remove(&status[place - 1])?); }
            let first = usize::from(is_in(place));
            for pair in ended[first..].chunks(2) {
                let chain = chains.remove(&pair[0])?;
                if pair.len() == 1 { above = Some(chain); continue; }
                // It ends here: every corner left is in sight.
                for w in chain.windows(2) { if turn(at(w[0]), at(w[1]), at(p)) < 0 { add(w[0], p, w[1]); } }
            }
        }
        if let Some(chain) = &mut below {
            while let [.., a, b] = chain[..] {
                if turn(at(a), at(b), at(p)) >= 0 { break; }
                add(a, p, b);
                chain.pop();
            }
            chain.push(p);
        }
        if let Some(chain) = &mut above {
            let mut gone = 0;
            while let [b, a, ..] = chain[gone..] {
                if turn(at(p), at(b), at(a)) >= 0 { break; }
                add(p, a, b);
                gone += 1;
            }
            chain.splice(..gone, [p]);
        }
        // What is inside to the right of it.
        if started.is_empty() {
            match (below, above) {
                (Some(mut chain), Some(more)) => {
                    chain.extend(&more[1..]);
                    chains.insert(status[place - 1], chain);
                }
                (None, None) => {}
                _ => return None,
            }
            return Some(());
        }
        let first = usize::from(below.is_some());
        if below.is_some() != is_in(place) || (started.len() - first) % 2 != usize::from(above.is_some()) { return None; }
        if let Some(chain) = below { chains.insert(status[place - 1], chain); }
        for pair in started[first..].chunks(2) {
            chains.insert(pair[0], if pair.len() == 1 { above.take()? } else { vec![p] });
        }
        Some(())
    })?;
    Some(out)
}

/// The outlines, one after the other.
fn loops(grid: &Grid, outline: &[([usize; 2], bool)]) -> Vec<Vec<usize>> {
    let mut from: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut starts = Vec::new();
    for &([a, b], is_above) in outline {
        let (a, b) = if is_above { (a, b) } else { (b, a) };
        from.entry(a).or_default().push(b);
        starts.push(a);
    }
    starts.sort_unstable_by_key(|&n| grid.nodes[n]);
    let mut all = Vec::new();
    for first in starts {
        while let Some(mut to) = from.get_mut(&first).and_then(Vec::pop) {
            let mut one = vec![grid.corner[first]];
            let mut last = first;
            while to != first {
                one.push(grid.corner[to]);
                // Of several, the first one met going round to the right from
                // where it came: the inside stays in one piece.
                let Some(next) = from.get_mut(&to).filter(|n| !n.is_empty()) else { break };
                let (p, back) = (grid.nodes[to], grid.nodes[last]);
                let rank = |n: usize| {
                    let q = grid.nodes[n];
                    // Half a turn or less to the right of `back`, or more.
                    (turn(p, back, q) > 0, q)
                };
                let mut best = 0;
                for i in 1..next.len() {
                    let ((half, q), (best_half, best_q)) = (rank(next[i]), rank(next[best]));
                    if !half & best_half || half == best_half && turn(p, best_q, q) > 0 { best = i; }
                }
                last = to;
                to = next.swap_remove(best);
            }
            all.push(one);
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(corners: &[V3], t: &Tessellated) -> f64 {
        let at = |i: usize| if i < corners.len() { corners[i] } else { t.made[i - corners.len()].at };
        t.triangles.iter().map(|t| {
            let [a, b, c] = t.map(|c| at(c.0));
            let one = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0;
            // (Slivers may be thinner than a step of the grid, 1e-9 of 1000.)
            assert!(one > -1e-3, "every triangle turns left: {one}");
            one
        }).sum()
    }

    fn run(contours: &[&[(f64, f64)]], rule: Rule) -> (Vec<V3>, Tessellated) {
        let corners: Vec<V3> = contours.iter().flat_map(|c| c.iter().map(|p| [p.0, p.1, 0.0])).collect();
        let mut n = 0;
        let numbered: Vec<Vec<usize>> = contours.iter().map(|c| { n += c.len(); (n - c.len()..n).collect() }).collect();
        let t = tessellate(&corners, &numbered, [0.0, 0.0, 1.0], rule, 0.0, false).unwrap();
        (corners, t)
    }

    const SQUARE: &[(f64, f64)] = &[(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0)];

    /// Edges nearly parallel meet where they do, though their turns are lost
    /// in a real number's rounding.
    #[test]
    fn edges_nearly_parallel_meet_on_themselves() {
        let [a, b, c, d]: [At; 4] = [(60_543_433, 244_259_761), (368_047_227, 413_031_228), (-536_869_920, -83_626_691), (536_870_169, 505_688_607)];
        assert!(turn(c, d, a) * turn(c, d, b) < 0);
        let at = meeting(a, b, c, d);
        let off = |p: At, q: At| {
            let (x, y) = ((q.0 - p.0) as f64, (q.1 - p.1) as f64);
            (x * (at.1 - p.1) as f64 - y * (at.0 - p.0) as f64).abs() / x.hypot(y)
        };
        assert!(off(a, b) <= 1.0 && off(c, d) <= 1.0 && (a.0..=b.0).contains(&at.0) && (a.1..=b.1).contains(&at.1), "{at:?}");
        assert_eq!(meeting((-5, 0), (5, 0), (1, -7), (1, 7)), (1, 0));
        assert_eq!(meeting((0, 0), (3, -3), (0, -1), (3, -1)), (1, -1));
        let h = 1i64 << 29;
        assert_eq!(meeting((-h, -h), (h, h), (h, -h), (-h, h)), (0, 0));
    }

    /// Edges that nearly all cross are given up before they take all memory.
    #[test]
    fn too_many_crossings_are_refused() {
        let n = 3000;
        let corners: Vec<V3> = (0..n).map(|i| [f64::from(i), if i % 2 == 0 { 0.0 } else { 1000.0 }, 0.0]).chain((0..n).map(|i| [if i % 2 == 0 { 0.0 } else { 3000.0 }, f64::from(i) / 3.0, 0.0])).collect();
        let all = vec![(0..corners.len()).collect()];
        assert_eq!(tessellate(&corners, &all, [0.0, 0.0, 1.0], Rule::Odd, 0.0, false), Err(TooMuch));
    }

    #[test]
    fn the_normal_is_found_at_any_size() {
        let l = [[0.0, 0.0, 0.0], [0.0, 2.0, 0.0], [1.0, 2.0, 0.0], [1.0, 1.0, 0.0], [2.0, 1.0, 0.0], [2.0, 0.0, 0.0]];
        for size in [1e-120, 1e-81, 1.0, 1e76, 1e149] {
            let n = normal_of(&l.map(|c: V3| c.map(|v| v * size)), &[vec![0, 1, 2, 3, 4, 5]]);
            assert!(n[2] < 0.0 && n[0] == 0.0 && n[1] == 0.0, "{size}: {n:?}");
        }
        assert_eq!(normal_of(&[[1.0; 3]; 3], &[vec![0, 1, 2]]), [0.0, 0.0, 1.0]);
    }

    #[test]
    fn a_square_is_two_triangles() {
        let (c, t) = run(&[SQUARE], Rule::Odd);
        assert_eq!((t.triangles.len(), t.made.len(), area(&c, &t)), (2, 0, 16.0));
        assert_eq!(t.triangles.iter().flatten().filter(|c| !c.1).count(), 2, "the diagonal, from both sides");
    }

    #[test]
    fn a_hole_is_left_out() {
        let hole: &[(f64, f64)] = &[(1.0, 1.0), (1.0, 3.0), (3.0, 3.0), (3.0, 1.0)];
        for rule in [Rule::Odd, Rule::NonZero, Rule::Positive] {
            let (c, t) = run(&[SQUARE, hole], rule);
            assert_eq!((area(&c, &t), t.triangles.len()), (12.0, 8));
        }
        let turned: Vec<(f64, f64)> = hole.iter().rev().copied().collect();
        for (rule, a) in [(Rule::Odd, 12.0), (Rule::NonZero, 16.0), (Rule::Positive, 16.0), (Rule::AbsGeqTwo, 4.0), (Rule::Negative, 0.0)] {
            let (c, t) = run(&[SQUARE, &turned], rule);
            assert_eq!(area(&c, &t), a, "{rule:?}");
        }
    }

    #[test]
    fn a_star_crosses_itself() {
        let star: Vec<(f64, f64)> = (0..5).map(|i| (f64::from(i) * 4.0 * std::f64::consts::PI / 5.0).sin_cos()).collect();
        let (c, all) = run(&[&star], Rule::NonZero);
        let (c2, points) = run(&[&star], Rule::Odd);
        let (c3, middle) = run(&[&star], Rule::AbsGeqTwo);
        let (star, tips, pentagon) = (area(&c, &all).abs(), area(&c2, &points).abs(), area(&c3, &middle).abs());
        // (It goes round to the right, so what turns left is seen from behind.)
        assert!((star - 1.122_569_941).abs() < 1e-6 && (tips + pentagon - star).abs() < 1e-6, "{star} {tips} {pentagon}");
        assert_eq!(all.made.len(), 5);
        for m in &all.made {
            assert!(m.is_needed && (m.parts.iter().sum::<f32>() - 1.0).abs() < 1e-6 && m.of.iter().all(|c| c.is_some_and(|c| c < 5)));
            assert!((m.at[0].hypot(m.at[1]) - 0.381_966).abs() < 1e-6);
        }
    }

    #[test]
    fn a_polygon_may_lie_in_any_plane() {
        // Seen from below, and from a side; its own normal found out.
        let corners: Vec<V3> = vec![[0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 1.0], [0.0, 1.0, 0.0]];
        for (order, normal, want) in [(vec![0, 1, 2, 3], [0.0; 3], -1.0), (vec![3, 2, 1, 0], [0.0; 3], 1.0), (vec![0, 1, 2, 3], [1.0, 0.0, 0.0], 1.0)] {
            let t = tessellate(&corners, &[order], normal, Rule::Odd, 0.0, false).unwrap();
            let twice: f64 = t.triangles.iter().map(|t| {
                let [a, b, c] = t.map(|c| corners[c.0]);
                cross(sub(b, a), sub(c, a))[0]
            }).sum();
            assert_eq!((t.triangles.len(), twice / 2.0), (2, want));
        }
    }

    #[test]
    fn outlines_have_the_inside_on_their_left() {
        let hole = [(1.0, 1.0), (3.0, 1.0), (3.0, 3.0), (1.0, 3.0)];
        let corners: Vec<V3> = SQUARE.iter().chain(&hole).map(|p| [p.0, p.1, 0.0]).collect();
        let t = tessellate(&corners, &[vec![0, 1, 2, 3], vec![4, 5, 6, 7]], [0.0, 0.0, 1.0], Rule::Odd, 0.0, true).unwrap();
        assert_eq!(t.loops, [vec![0, 1, 2, 3], vec![4, 7, 6, 5]]);
        // Two squares that touch at a corner are two outlines.
        let two: Vec<V3> = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (2.0, 1.0), (2.0, 2.0), (1.0, 2.0), (1.0, 1.0), (0.0, 1.0)].map(|p| [p.0, p.1, 0.0]).to_vec();
        let t = tessellate(&two, &[(0..8).collect()], [0.0, 0.0, 1.0], Rule::Odd, 0.0, true).unwrap();
        let mut lengths: Vec<usize> = t.loops.iter().map(Vec::len).collect();
        lengths.sort_unstable();
        assert_eq!((lengths, t.made.len(), t.made[0].is_needed), (vec![4, 4], 1, false));
    }

    /// Whatever the edges do, the triangles cover as much as the rule says,
    /// counted point by point.
    #[test]
    fn any_polygon_is_covered_once() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = |n: u64| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; seed % n };
        for round in 0..3000 {
            // On few places, so that corners and edges fall together.
            let side = [4, 7, 1000][round % 3];
            let contours: Vec<Vec<(f64, f64)>> = (0..1 + next(3)).map(|_| (0..3 + next(8)).map(|_| (next(side) as f64, next(side) as f64)).collect()).collect();
            let all: Vec<&[(f64, f64)]> = contours.iter().map(Vec::as_slice).collect();
            for rule in [Rule::Odd, Rule::NonZero, Rule::Positive, Rule::Negative, Rule::AbsGeqTwo] {
                let (corners, t) = run(&all, rule);
                area(&corners, &t);
                let at = |i: usize| if i < corners.len() { corners[i] } else { t.made[i - corners.len()].at };
                for _ in 0..20 {
                    let p = (next(side * 97) as f64 / 97.0 + 0.003_1, next(side * 89) as f64 / 89.0 + 0.001_7);
                    let mut winding = 0;
                    let (mut near, mut covers) = (false, 0);
                    for c in &contours {
                        for (i, a) in c.iter().enumerate() {
                            let b = c[(i + 1) % c.len()];
                            let s = (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
                            near |= s.abs() < 1e-3 * (1.0 + (b.0 - a.0).hypot(b.1 - a.1));
                            if a.1 <= p.1 && b.1 > p.1 && s > 0.0 { winding += 1; }
                            if a.1 > p.1 && b.1 <= p.1 && s < 0.0 { winding -= 1; }
                        }
                    }
                    if near { continue; }
                    for t in &t.triangles {
                        let c = t.map(|c| at(c.0));
                        let is_left = |a: V3, b: V3| (b[0] - a[0]) * (p.1 - a[1]) - (b[1] - a[1]) * (p.0 - a[0]) > 0.0;
                        covers += i32::from(is_left(c[0], c[1]) && is_left(c[1], c[2]) && is_left(c[2], c[0]));
                    }
                    assert_eq!(covers, i32::from(rule.is_inside(winding)), "round {round}, {rule:?}, {p:?} in {contours:?}");
                }
            }
        }
    }

    #[test]
    fn a_large_polygon_is_not_slow() {
        let n = 20_000;
        let ring: Vec<(f64, f64)> = (0..n).map(|i| {
            let (s, c) = (f64::from(i) / f64::from(n) * std::f64::consts::TAU).sin_cos();
            let r = if i % 2 == 0 { 1.0 } else { 0.9 };
            (c * r, s * r)
        }).collect();
        let (c, t) = run(&[&ring], Rule::Odd);
        assert_eq!((t.triangles.len(), t.made.len()), (n as usize - 2, 0));
        assert!(area(&c, &t) > 2.8);
    }
}
