// SPDX-License-Identifier: GPL-3.0-or-later
//
// GPI regions and the scan conversion shared by the shape rasteriser and
// regions made from paths.
//
// A `Region` is a set of pels held as y-bands: horizontal strips
// `y0..y1` (PM coordinates, y growing upwards, exclusive at the top) each
// with sorted, disjoint, non-touching x spans `x0..x1` (exclusive at the
// right). Bands are sorted bottom-up, do not overlap, are never empty, and
// two touching bands never have the same spans (they are merged), so equal
// pel sets have equal representations and `==` compares regions.
//
// This is the representation of `GpiCreateRegion` rectangles ("points on
// the right-hand and top boundaries are not included") and of clipping: a
// draw through a presentation space with a clip region keeps only the pels
// of the region (`Surface::draw_clipped`).

/// Region coordinates are bounded to ± this, the range of GPI coordinates
/// in a `GPIF_LONG` presentation space (28 bits, signed); offsets saturate
/// there, so region arithmetic cannot overflow.
pub const REGION_COORD_LIMIT: i32 = 1 << 27;

/// Most rectangles in one region. Guest calls whose result would need more
/// (an exotic combination, a path with many rows) fail instead of growing
/// host memory without bound.
pub const MAX_REGION_RECTS: usize = 16384;

/// Shapes turned into regions (clip paths, `GpiPathToRegion`) are scan
/// converted within ± this, well beyond any surface (`MAX_SURFACE_DIM`);
/// points further out are clamped.
pub const RASTER_LIMIT: i32 = 16384;

/// Most spans a shape's rows may hold while it is scan converted into a
/// region (`Region::from_figures`): a hostile path, or a wide brush along
/// it, could otherwise take several GB before the region is checked
/// against [`MAX_REGION_RECTS`] (code review 2026-12-08). About 32 MB.
pub const MAX_RASTER_SPANS: usize = 1 << 22;

/// Most steps while a shape is scan converted: spans added, merged or not,
/// and pels of the edges a brush is swept along (one span per row of a
/// segment's sweep, `brush_segment`), so this bounds the time a hostile
/// shape takes.
pub const MAX_RASTER_STEPS: usize = 1 << 26;

/// Most rectangles a part of a region being built from rectangles may
/// hold (`Region::from_rects` joins them by halves): a part can hold more
/// than the whole. About 4 MB of spans.
pub const MAX_BUILD_RECTS: usize = 1 << 18;

/// The widest boundary brush scan converted (a square `boundary` pels on
/// a side): as wide as the area shapes are converted in.
pub const MAX_BOUNDARY: u32 = 2 * RASTER_LIMIT as u32;

/// The rows of a shape being scan converted, with the spans they hold in
/// all, within [`MAX_RASTER_SPANS`].
struct RasterRows {
    rows: Vec<Vec<(i32, i32)>>,
    total: usize,
    /// Spans added so far, up to [`MAX_RASTER_STEPS`].
    steps: usize,
    /// A row's length when it was last merged.
    merged: Vec<usize>,
    over: bool,
}

impl RasterRows {
    fn new(n: usize) -> RasterRows {
        RasterRows { rows: vec![Vec::new(); n], total: 0, steps: 0, merged: vec![0; n], over: false }
    }

    /// Add `span` to row `r` (in range); a row that doubled since it was
    /// last merged is merged again, so overlapping spans (a brush along a
    /// line) do not pile up.
    fn push(&mut self, r: usize, span: (i32, i32)) {
        if self.over { return; }
        let row = &mut self.rows[r];
        row.push(span);
        self.total += 1;
        if row.len() > 2 * self.merged[r] + 64 {
            let before = row.len();
            row.sort_unstable();
            merge_sorted(row);
            self.total -= before - row.len();
            self.merged[r] = row.len();
        }
        self.spend(1);
    }

    /// Count `n` steps of work.
    fn spend(&mut self, n: usize) {
        self.steps += n;
        if self.total > MAX_RASTER_SPANS || self.steps > MAX_RASTER_STEPS { self.over = true; }
    }
}

/// A rectangle of pels `x0..x1` × `y0..y1` (exclusive at the right and top).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl RRect {
    pub const fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> RRect {
        RRect { x0, y0, x1, y1 }
    }

    pub fn is_empty(&self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    /// Clamped to ±[`REGION_COORD_LIMIT`].
    fn bounded(self) -> RRect {
        let l = |v: i32| v.clamp(-REGION_COORD_LIMIT, REGION_COORD_LIMIT);
        RRect::new(l(self.x0), l(self.y0), l(self.x1), l(self.y1))
    }
}

/// How `Region::combine` joins two regions (`CRGN_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetOp {
    /// Union.
    Or,
    /// The first region only.
    Copy,
    /// Pels in exactly one of them.
    Xor,
    /// Intersection.
    And,
    /// Pels of the first that are not in the second.
    Diff,
}

impl SetOp {
    fn keep(self, a: bool, b: bool) -> bool {
        match self {
            SetOp::Or => a || b,
            SetOp::Copy => a,
            SetOp::Xor => a != b,
            SetOp::And => a && b,
            SetOp::Diff => a && !b,
        }
    }
}

/// How much of a rectangle lies in a region (`RRGN_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlap {
    Outside,
    Partial,
    Inside,
}

/// The shape of a region (`RGN_NULL`, `RGN_RECT`, `RGN_COMPLEX`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Complexity {
    Null,
    Rect,
    Complex,
}

/// The order `Region::rects` lists rectangles in (`RECTDIR_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RectOrder {
    LeftRightTopBottom,
    RightLeftTopBottom,
    LeftRightBottomTop,
    RightLeftBottomTop,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Band {
    y0: i32,
    y1: i32,
    spans: Vec<(i32, i32)>,
}

/// A set of pels (see the module documentation).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Region {
    bands: Vec<Band>,
}

/// Merge sorted (by start) spans that overlap or touch.
fn merge_sorted(spans: &mut Vec<(i32, i32)>) {
    let mut out: Vec<(i32, i32)> = Vec::with_capacity(spans.len());
    for &(s, e) in spans.iter() {
        if s >= e { continue; }
        match out.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => out.push((s, e)),
        }
    }
    *spans = out;
}

/// Combine two sorted, disjoint span lists.
fn combine_spans(a: &[(i32, i32)], b: &[(i32, i32)], op: SetOp) -> Vec<(i32, i32)> {
    let mut xs: Vec<i32> = a.iter().chain(b).flat_map(|&(s, e)| [s, e]).collect();
    xs.sort_unstable();
    xs.dedup();
    let (mut ia, mut ib) = (0, 0);
    let mut out: Vec<(i32, i32)> = Vec::new();
    for w in xs.windows(2) {
        let (x0, x1) = (w[0], w[1]);
        while ia < a.len() && a[ia].1 <= x0 { ia += 1; }
        while ib < b.len() && b[ib].1 <= x0 { ib += 1; }
        let in_a = ia < a.len() && a[ia].0 <= x0;
        let in_b = ib < b.len() && b[ib].0 <= x0;
        if op.keep(in_a, in_b) {
            match out.last_mut() {
                Some(last) if last.1 == x0 => last.1 = x1,
                _ => out.push((x0, x1)),
            }
        }
    }
    out
}

impl Region {
    pub fn empty() -> Region {
        Region::default()
    }

    /// The pels of one rectangle (empty if it is).
    pub fn rect(r: RRect) -> Region {
        let r = r.bounded();
        if r.is_empty() { return Region::empty(); }
        Region { bands: vec![Band { y0: r.y0, y1: r.y1, spans: vec![(r.x0, r.x1)] }] }
    }

    /// Every pel GPI coordinates can address.
    pub fn infinite() -> Region {
        let l = REGION_COORD_LIMIT;
        Region::rect(RRect::new(-l, -l, l, l))
    }

    /// The union of `rects` (they may overlap); `None` when the result has
    /// more than [`MAX_REGION_RECTS`] rectangles. Joined by halves, each
    /// join linear in its operands (round seven): a sweep up the bands
    /// sorted every rectangle crossing each band, so 16 000 tall
    /// rectangles a row apart took 1.5 s (release) for a region of nine.
    /// A half may hold more rectangles than the whole, up to
    /// [`MAX_BUILD_RECTS`].
    pub fn from_rects(rects: &[RRect]) -> Option<Region> {
        let mut parts: Vec<Region> = rects.iter().map(|r| r.bounded()).filter(|r| !r.is_empty())
            .map(Region::rect).collect();
        while parts.len() > 1 {
            let mut joined = Vec::with_capacity(parts.len().div_ceil(2));
            let mut halves = parts.into_iter();
            while let Some(a) = halves.next() {
                joined.push(match halves.next() {
                    Some(b) => Region::combine_within(&a, &b, SetOp::Or, MAX_BUILD_RECTS)?,
                    None => a,
                });
            }
            parts = joined;
        }
        let region = parts.pop().unwrap_or_else(Region::empty);
        (region.rect_count() <= MAX_REGION_RECTS).then_some(region)
    }

    /// The sweep [`Self::from_rects`] made before round seven, the
    /// reference its joins are tested against.
    #[cfg(test)]
    fn from_rects_by_sweep(rects: &[RRect]) -> Option<Region> {
        let mut rects: Vec<RRect> = rects.iter().map(|r| r.bounded()).filter(|r| !r.is_empty()).collect();
        let mut ys: Vec<i32> = rects.iter().flat_map(|r| [r.y0, r.y1]).collect();
        ys.sort_unstable();
        ys.dedup();
        // A sweep up the bands: the rectangles are taken in order of their
        // bottom edge into the set covering the band and leave it past
        // their top, so each band looks only at the rectangles crossing it
        // (not at every rectangle, quadratic in them).
        rects.sort_unstable_by_key(|r| r.y0);
        let mut next = 0;
        let mut active: Vec<RRect> = Vec::new();
        let mut region = Region::empty();
        let mut count = 0;
        let mut spans = Vec::new();
        for w in ys.windows(2) {
            let (y0, y1) = (w[0], w[1]);
            active.retain(|r| r.y1 > y0);
            while next < rects.len() && rects[next].y0 <= y0 {
                active.push(rects[next]);
                next += 1;
            }
            // Bands are cut at every edge, so an active rectangle covers
            // the whole band.
            spans.clear();
            spans.extend(active.iter().map(|r| (r.x0, r.x1)));
            spans.sort_unstable();
            merge_sorted(&mut spans);
            count += region.push_band(y0, y1, &spans);
            if count > MAX_REGION_RECTS { return None; }
        }
        Some(region)
    }

    /// Build from rows: `rows[i]` holds the spans (any order, may overlap)
    /// of PM row `y0 + i`. `None` when too complex.
    pub fn from_rows(y0: i32, rows: Vec<Vec<(i32, i32)>>) -> Option<Region> {
        let mut region = Region::empty();
        let mut count = 0;
        for (i, mut spans) in rows.into_iter().enumerate() {
            spans.sort_unstable();
            merge_sorted(&mut spans);
            let y = y0 + i as i32;
            count += region.push_band(y, y + 1, &spans);
            if count > MAX_REGION_RECTS { return None; }
        }
        Some(region)
    }

    /// Append a band above every existing one, merging it into the top band
    /// when it touches it with the same spans. Returns how many rectangles
    /// it added (none when merged), so builders keep a running count instead
    /// of recounting every band each time (quadratic in the bands).
    fn push_band(&mut self, y0: i32, y1: i32, spans: &[(i32, i32)]) -> usize {
        if spans.is_empty() || y0 >= y1 { return 0; }
        if let Some(last) = self.bands.last_mut()
            && last.y1 == y0 && last.spans == spans
        {
            last.y1 = y1;
            return 0;
        }
        self.bands.push(Band { y0, y1, spans: spans.to_vec() });
        spans.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bands.is_empty()
    }

    /// Number of rectangles (one per span of each band).
    pub fn rect_count(&self) -> usize {
        self.bands.iter().map(|b| b.spans.len()).sum()
    }

    pub fn complexity(&self) -> Complexity {
        match self.rect_count() {
            0 => Complexity::Null,
            1 => Complexity::Rect,
            _ => Complexity::Complex,
        }
    }

    /// The smallest rectangle holding every pel; `None` when empty.
    pub fn bounds(&self) -> Option<RRect> {
        let (first, last) = (self.bands.first()?, self.bands.last()?);
        let x0 = self.bands.iter().map(|b| b.spans[0].0).min()?;
        let x1 = self.bands.iter().map(|b| b.spans[b.spans.len() - 1].1).max()?;
        Some(RRect::new(x0, first.y0, x1, last.y1))
    }

    /// The rectangles, in `order` (the band's rectangles share their y
    /// range; within a band, x order).
    pub fn rects(&self, order: RectOrder) -> Vec<RRect> {
        let top_first = matches!(order, RectOrder::LeftRightTopBottom | RectOrder::RightLeftTopBottom);
        let right_first = matches!(order, RectOrder::RightLeftTopBottom | RectOrder::RightLeftBottomTop);
        let band_rects = |b: &Band| -> Vec<RRect> {
            let mut v: Vec<RRect> = b.spans.iter().map(|&(x0, x1)| RRect::new(x0, b.y0, x1, b.y1)).collect();
            if right_first { v.reverse(); }
            v
        };
        if top_first {
            self.bands.iter().rev().flat_map(band_rects).collect()
        } else {
            self.bands.iter().flat_map(band_rects).collect()
        }
    }

    /// The spans of PM row `y` (empty outside the region).
    pub fn spans_at(&self, y: i32) -> &[(i32, i32)] {
        let i = self.bands.partition_point(|b| b.y1 <= y);
        match self.bands.get(i) {
            Some(b) if b.y0 <= y => &b.spans,
            _ => &[],
        }
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        self.spans_at(y).iter().any(|&(s, e)| s <= x && x < e)
    }

    /// How much of `r` lies in the region (an empty `r` is outside).
    pub fn overlap(&self, r: RRect) -> Overlap {
        if r.is_empty() { return Overlap::Outside; }
        let inter = Region::combine(self, &Region::rect(r), SetOp::And);
        match inter {
            Some(i) if i.is_empty() => Overlap::Outside,
            Some(i) if i == Region::rect(r) => Overlap::Inside,
            _ => Overlap::Partial,
        }
    }

    /// Move every pel by `(dx, dy)` (saturating at the coordinate limit).
    pub fn offset(&mut self, dx: i32, dy: i32) {
        let l = REGION_COORD_LIMIT;
        let mv = |v: i32, d: i32| v.saturating_add(d).clamp(-l, l);
        for b in &mut self.bands {
            b.y0 = mv(b.y0, dy);
            b.y1 = mv(b.y1, dy);
            for s in &mut b.spans {
                *s = (mv(s.0, dx), mv(s.1, dx));
            }
            b.spans.retain(|&(s, e)| s < e);
            merge_sorted(&mut b.spans);
        }
        // Clamping can collapse bands or spans at the limits: rebuild.
        let bands = std::mem::take(&mut self.bands);
        for b in bands {
            self.push_band(b.y0, b.y1, &b.spans);
        }
    }

    /// `a` joined with `b` by `op`; `None` when the result would have more
    /// than [`MAX_REGION_RECTS`] rectangles.
    pub fn combine(a: &Region, b: &Region, op: SetOp) -> Option<Region> {
        Region::combine_within(a, b, op, MAX_REGION_RECTS)
    }

    /// [`Self::combine`], `None` past `max` rectangles.
    fn combine_within(a: &Region, b: &Region, op: SetOp, max: usize) -> Option<Region> {
        if op == SetOp::Copy { return Some(a.clone()); }
        let mut ys: Vec<i32> = a.bands.iter().chain(&b.bands).flat_map(|b| [b.y0, b.y1]).collect();
        ys.sort_unstable();
        ys.dedup();
        let (mut ia, mut ib) = (0, 0);
        let mut out = Region::empty();
        let mut count = 0;
        for w in ys.windows(2) {
            let (y0, y1) = (w[0], w[1]);
            while ia < a.bands.len() && a.bands[ia].y1 <= y0 { ia += 1; }
            while ib < b.bands.len() && b.bands[ib].y1 <= y0 { ib += 1; }
            let sa: &[(i32, i32)] = match a.bands.get(ia) { Some(x) if x.y0 <= y0 => &x.spans, _ => &[] };
            let sb: &[(i32, i32)] = match b.bands.get(ib) { Some(x) if x.y0 <= y0 => &x.spans, _ => &[] };
            if sa.is_empty() && sb.is_empty() { continue; }
            let spans = combine_spans(sa, sb, op);
            count += out.push_band(y0, y1, &spans);
            if count > max { return None; }
        }
        Some(out)
    }

    /// The region with x and y swapped (the reference [`Self::frame`] is
    /// tested against).
    #[cfg(test)]
    fn transposed(&self) -> Option<Region> {
        let rects: Vec<RRect> = self.rects(RectOrder::LeftRightBottomTop).into_iter()
            .map(|r| RRect::new(r.y0, r.x0, r.y1, r.x1)).collect();
        Region::from_rects(&rects)
    }

    /// Pels whose horizontal neighbours up to `d` pels away are all in
    /// the region.
    fn eroded_x(&self, d: i32) -> Region {
        let mut out = Region::empty();
        for b in &self.bands {
            let spans: Vec<(i32, i32)> = b.spans.iter()
                .map(|&(s, e)| (s.saturating_add(d), e.saturating_sub(d)))
                .filter(|&(s, e)| s < e).collect();
            // Bands that become equal are merged by push_band only when
            // they touch the previous one, which the representation needs.
            out.push_band(b.y0, b.y1, &spans);
        }
        out
    }

    /// The frame of `GpiFrameRegion`: the pels of the region less than
    /// `cx` pels (horizontally) or `cy` pels (vertically) inside its
    /// boundary, so a `cx` × `cy` rectangle traced along the inside of the
    /// boundary covers it. `None` when too complex.
    pub fn frame(&self, cx: i32, cy: i32) -> Option<Region> {
        let (cx, cy) = (cx.clamp(0, REGION_COORD_LIMIT), cy.clamp(0, REGION_COORD_LIMIT));
        // Erosion by a box is erosion by its rows then by its columns.
        let inner = self.eroded_x(cx).eroded_y(cy)?;
        Region::combine(self, &inner, SetOp::Diff)
    }

    /// Pels whose vertical neighbours up to `d` pels away are all in the
    /// region; `None` when too complex. By doubling (round seven): the
    /// pels `y` whose rows `y .. y + n` are all in, `run(n)`, follow from
    /// `run(a + b) = run(a) ∩ run(b)` moved down `a`, so `run(2d + 1)`,
    /// moved up `d`, takes O(log d) combinations. Before, the region was
    /// transposed, rebuilt from its rectangles, which took minutes for a
    /// tall region of many bands (the `gpi_region` fuzz target).
    fn eroded_y(&self, d: i32) -> Option<Region> {
        if d <= 0 { return Some(self.clone()); }
        // Within `REGION_COORD_LIMIT`, 2 d + 1 and every move fit an i32.
        let mut left = 2 * d + 1;
        let (mut pow, mut pow_len) = (self.clone(), 1);
        let mut run: Option<(Region, i32)> = None;
        loop {
            if left & 1 != 0 {
                run = Some(match run {
                    None => (pow.clone(), pow_len),
                    Some((r, len)) => (Region::combine(&r, &pow.moved_y(-len), SetOp::And)?, len + pow_len),
                });
            }
            left >>= 1;
            if left == 0 || pow.bands.is_empty() { break; }
            pow = Region::combine(&pow, &pow.moved_y(-pow_len), SetOp::And)?;
            pow_len *= 2;
        }
        // A power left empty leaves every longer run empty.
        match run {
            Some((r, _)) if left == 0 => Some(r.moved_y(d)),
            _ => Some(Region::empty()),
        }
    }

    /// The region moved `dy` pels up, not clamped: a step of
    /// [`Self::eroded_y`], whose moves stay within three times
    /// `REGION_COORD_LIMIT`.
    fn moved_y(&self, dy: i32) -> Region {
        let mut out = self.clone();
        for b in &mut out.bands {
            (b.y0, b.y1) = (b.y0 + dy, b.y1 + dy);
        }
        out
    }

    /// The pels whose centres lie in the ellipse that fills `r`, so the
    /// same from every side; its rows are cut to ±[`RASTER_LIMIT`] as a
    /// shape's are. `None` when it needs more than [`MAX_REGION_RECTS`].
    pub fn ellipse(r: RRect) -> Option<Region> {
        if r.is_empty() { return Some(Region::empty()); }
        let (a, b) = ((r.x1 as f64 - r.x0 as f64) / 2.0, (r.y1 as f64 - r.y0 as f64) / 2.0);
        let (cx, cy) = (r.x0 as f64 + a, r.y0 as f64 + b);
        let (y0, y1) = (r.y0.max(-RASTER_LIMIT), r.y1.min(RASTER_LIMIT));
        let rows = (y0..y1).map(|y| {
            let up = (y as f64 + 0.5 - cy) / b;
            let reach = a * (1.0 - up * up).max(0.0).sqrt();
            // The first and the last pel with its centre within reach.
            let (first, last) = ((cx - reach - 0.5).ceil() as i32, (cx + reach - 0.5).floor() as i32);
            if first <= last { vec![(first, last + 1)] } else { Vec::new() }
        }).collect();
        Region::from_rows(y0, rows)
    }

    /// The pels of `figures` (each a polygon through its points): the
    /// inside by `rule` (pel centres, as the shape rasteriser fills), when
    /// given, plus the pels a `boundary`-wide square brush covers along the
    /// figures' edges (each closed back to its start when `closed`); with
    /// no boundary the inside leaves out the bottom and right edges
    /// ([`Edges::TopLeft`]).
    /// Coordinates are clamped to ±[`RASTER_LIMIT`], the boundary to
    /// [`MAX_BOUNDARY`]. `None` when too complex: past
    /// [`MAX_RASTER_SPANS`] or [`MAX_RASTER_STEPS`] while it is converted, or
    /// [`MAX_REGION_RECTS`] after.
    pub fn from_figures(figures: &[(&[(i32, i32)], bool)], rule: Option<FillRule>, boundary: u32) -> Option<Region> {
        let boundary = boundary.min(MAX_BOUNDARY);
        let lim = |(x, y): (i32, i32)| (x.clamp(-RASTER_LIMIT, RASTER_LIMIT), y.clamp(-RASTER_LIMIT, RASTER_LIMIT));
        let figs: Vec<(Vec<(i32, i32)>, bool)> = figures.iter()
            .map(|(p, c)| (p.iter().copied().map(lim).collect(), *c)).collect();
        let all = figs.iter().flat_map(|(p, _)| p.iter().copied());
        let reach = boundary as i32 / 2 + 1;
        let (mut y0, mut y1) = (i32::MAX, i32::MIN);
        for (_, y) in all {
            (y0, y1) = (y0.min(y), y1.max(y));
        }
        if y0 > y1 { return Some(Region::empty()); }
        let (y0, y1) = (y0 - reach, y1 + reach);
        let mut rows = RasterRows::new((y1 - y0 + 1) as usize);
        let edges = if boundary == 0 { Edges::TopLeft } else { Edges::Centres };
        if let Some(rule) = rule {
            let segs = fill_segments(figs.iter().map(|(p, _)| p.as_slice()));
            let mut spans = Vec::new();
            for i in 0..rows.rows.len() {
                scan_row(&segs, rule, edges, y0 + i as i32, &mut spans);
                for &(a, b) in &spans { rows.push(i, (a, b + 1)); }
                if rows.over { return None; }
            }
        }
        if boundary > 0 {
            let w = boundary as i32;
            let (lo, hi) = (-(w - 1) / 2, w / 2);
            let bounds = (-RASTER_LIMIT - w, -RASTER_LIMIT - w, RASTER_LIMIT + w, RASTER_LIMIT + w);
            let mut line = Vec::new();
            for (pts, closed) in &figs {
                for seg in outline_segments(pts, *closed) {
                    brush_segment(seg, bounds, (lo, hi), y0, &mut rows, &mut line);
                    if rows.over { return None; }
                }
            }
        }
        Region::from_rows(y0, rows.rows)
    }
}

/// Add to `rows` (the first at `y0`) the pels a square brush covers along
/// `seg`, the brush reaching `lo..=hi` around each pel of the segment's
/// walk (round seven P8): one span a row, not a span per pel and row of
/// the brush. Along a walk x and y only ever step one way, so the walk's
/// pels a row's brush reaches (those of the rows `row - hi ..= row - lo`)
/// span from the leftmost to the rightmost x of the first and last of
/// those rows, and the brush's squares at consecutive pels overlap or
/// touch: the same pels as a square per pel. `line` is scratch: each walk
/// row's leftmost and rightmost x. Each pel walked counts a step.
fn brush_segment(seg: Segment, bounds: (i32, i32, i32, i32), (lo, hi): (i32, i32), y0: i32,
                 rows: &mut RasterRows, line: &mut Vec<(i32, i32, i32)>) {
    line.clear();
    let mut walked = 0;
    walk_segment(seg, bounds, |x, y| {
        walked += 1;
        match line.last_mut() {
            Some((ly, x0, x1)) if *ly == y => { *x0 = (*x0).min(x); *x1 = (*x1).max(x); }
            _ => line.push((y, x, x)),
        }
    });
    rows.spend(walked);
    let (Some(&(ya, ..)), Some(&(yb, ..))) = (line.first(), line.last()) else { return };
    if ya > yb { line.reverse(); }
    let (ya, yb) = (ya.min(yb), ya.max(yb));
    // Only the brush's rows inside the shape's.
    let last = y0 + rows.rows.len() as i32 - 1;
    for row in (ya + lo).max(y0)..=(yb + hi).min(last) {
        if rows.over { return; }
        let (a, b) = ((row - hi).max(ya), (row - lo).min(yb));
        let (first, end) = (line[(a - ya) as usize], line[(b - ya) as usize]);
        rows.push((row - y0) as usize, (first.1.min(end.1) + lo, first.2.max(end.2) + hi + 1));
    }
}

/// The interior rule of an area, path or polygon fill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillRule {
    /// Inside where a ray to infinity crosses the boundary an odd number
    /// of times (`BA_ALTERNATE`, `FPATH_ALTERNATE`, …).
    Alternate,
    /// Inside where the crossings, counted +1 or −1 by direction, do not
    /// sum to zero (`BA_WINDING`, `FPATH_WINDING`, …).
    Winding,
}

/// A polygon edge from the first point to the second.
pub type Segment = ((i32, i32), (i32, i32));

/// The edges the interior of `figures` is found from: each figure of at
/// least three points closed back to its start.
pub fn fill_segments<'a>(figures: impl Iterator<Item = &'a [(i32, i32)]>) -> Vec<Segment> {
    let mut segs = Vec::new();
    for pts in figures {
        if pts.len() < 3 { continue; }
        segs.extend(pts.windows(2).map(|w| (w[0], w[1])));
        segs.push((pts[pts.len() - 1], pts[0]));
    }
    segs
}

/// The edges an outline follows: consecutive points, plus the closing edge
/// when `closed` and there are more than two points; a single point is a
/// zero-length edge.
pub fn outline_segments(pts: &[(i32, i32)], closed: bool) -> Vec<Segment> {
    let mut segs: Vec<Segment> = pts.windows(2).map(|w| (w[0], w[1])).collect();
    if closed && pts.len() > 2 { segs.push((pts[pts.len() - 1], pts[0])); }
    if pts.len() == 1 { segs.push((pts[0], pts[0])); }
    segs
}

/// Which pels on the edges of a polygon its inside holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edges {
    /// Pel centres on the bottom, left and right edges (an edge spans
    /// [low y, high y)), as the shape rasteriser has always filled; with a
    /// one-pel boundary added, every edge pel.
    Centres,
    /// Without the bottom and right edges (`BA_EXCL`, `FPATH_EXCL`,
    /// `POLYGON_EXCL`): an edge spans (low y, high y], spans end before
    /// the right crossing.
    TopLeft,
}

/// The inside spans of PM row `y` (pel `x` inclusive ranges, sorted) of the
/// polygon edges `segs`: pel centres between edge crossings under `rule`,
/// with the edge pels `edges` says. A shared vertex counts once.
pub fn scan_row(segs: &[Segment], rule: FillRule, edges: Edges, y: i32, out: &mut Vec<(i32, i32)>) {
    out.clear();
    let yf = y as f64;
    let top_left = edges == Edges::TopLeft;
    let mut xs: Vec<(f64, i32)> = Vec::new();
    for &((ax, ay), (bx, by)) in segs {
        let (ayf, byf) = (ay as f64, by as f64);
        let crosses = if top_left {
            (ayf < yf && yf <= byf) || (byf < yf && yf <= ayf)
        } else {
            (ayf <= yf && yf < byf) || (byf <= yf && yf < ayf)
        };
        if crosses {
            let x = ax as f64 + (yf - ayf) * (bx - ax) as f64 / (byf - ayf);
            xs.push((x, if by > ay { 1 } else { -1 }));
        }
    }
    xs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut push = |a: f64, b: f64| {
        let from = a.ceil().clamp(i32::MIN as f64, i32::MAX as f64) as i32;
        let to = if top_left { b.ceil() - 1.0 } else { b.floor() };
        let to = to.clamp(i32::MIN as f64, i32::MAX as f64) as i32;
        if from <= to { out.push((from, to)); }
    };
    match rule {
        FillRule::Alternate => {
            for pair in xs.as_chunks::<2>().0 {
                push(pair[0].0, pair[1].0);
            }
        }
        FillRule::Winding => {
            let mut wind = 0;
            let mut start = 0.0;
            for &(x, d) in &xs {
                let before = wind;
                wind += d;
                if before == 0 && wind != 0 {
                    start = x;
                } else if before != 0 && wind == 0 {
                    push(start, x);
                }
            }
        }
    }
}

/// Clip the segment to `(xmin, ymin, xmax, ymax)` (inclusive, Liang–Barsky);
/// a segment with both ends inside is returned unchanged. `None` when it
/// misses the box.
pub fn clip_segment(((x1, y1), (x2, y2)): Segment, (xmin, ymin, xmax, ymax): (i32, i32, i32, i32))
                    -> Option<Segment> {
    let (xmin, ymin, xmax, ymax) = (xmin as f64, ymin as f64, xmax as f64, ymax as f64);
    let inside = |x: i32, y: i32| {
        (xmin..=xmax).contains(&(x as f64)) && (ymin..=ymax).contains(&(y as f64))
    };
    if inside(x1, y1) && inside(x2, y2) {
        return Some(((x1, y1), (x2, y2)));
    }
    let (fx, fy) = (x1 as f64, y1 as f64);
    let (dx, dy) = (x2 as f64 - fx, y2 as f64 - fy);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [(-dx, fx - xmin), (dx, xmax - fx), (-dy, fy - ymin), (dy, ymax - fy)] {
        if p == 0.0 {
            if q < 0.0 { return None; }
            continue;
        }
        let r = q / p;
        if p < 0.0 {
            if r > t1 { return None; }
            t0 = t0.max(r);
        } else {
            if r < t0 { return None; }
            t1 = t1.min(r);
        }
    }
    let at = |t: f64| ((fx + t * dx).round() as i32, (fy + t * dy).round() as i32);
    Some((at(t0), at(t1)))
}

/// Visit the pels of a segment (Bresenham, both ends included), clipped to
/// `bounds` first so the work is bounded by the box.
pub fn walk_segment(seg: Segment, bounds: (i32, i32, i32, i32), mut f: impl FnMut(i32, i32)) {
    let Some(((x1, y1), (x2, y2))) = clip_segment(seg, bounds) else { return };
    let (dx, dy) = ((x2 - x1).abs(), (y2 - y1).abs());
    let (sx, sy) = (if x1 < x2 { 1 } else { -1 }, if y1 < y2 { 1 } else { -1 });
    let (mut x, mut y, mut err) = (x1, y1, dx - dy);
    loop {
        f(x, y);
        if x == x2 && y == y2 { break; }
        let e2 = 2 * err;
        if e2 > -dy { err -= dy; x += sx; }
        if e2 < dx { err += dx; y += sy; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x0: i32, y0: i32, x1: i32, y1: i32) -> RRect {
        RRect::new(x0, y0, x1, y1)
    }

    fn pels(reg: &Region) -> usize {
        reg.rects(RectOrder::LeftRightBottomTop).iter()
            .map(|r| ((r.x1 - r.x0) * (r.y1 - r.y0)) as usize).sum()
    }

    /// Pel centres decide, so an ellipse is the same from every side, one
    /// that is hardly there keeps its pels, and a huge one is cut or
    /// refused rather than built without bound.
    #[test]
    fn an_ellipse_is_symmetrical_and_bounded() {
        for (w, h) in [(1, 1), (1, 9), (2, 2), (7, 4), (40, 21), (300, 5)] {
            for (x0, y0) in [(-3, -5), (0, 0), (11, 8)] {
                let r = RRect::new(x0, y0, x0 + w, y0 + h);
                let e = Region::ellipse(r).unwrap();
                let within = e.bounds().expect("some pels");
                assert!(within.x0 >= r.x0 && within.y0 >= r.y0 && within.x1 <= r.x1 && within.y1 <= r.y1);
                for y in r.y0..r.y1 {
                    for x in r.x0..r.x1 {
                        let v = e.contains(x, y);
                        assert_eq!(v, e.contains(r.x0 + r.x1 - 1 - x, y), "{w}x{h}: left and right");
                        assert_eq!(v, e.contains(x, r.y0 + r.y1 - 1 - y), "{w}x{h}: up and down");
                    }
                }
            }
        }
        assert!(Region::ellipse(RRect::new(5, 5, 5, 9)).unwrap().is_empty());
        let l = REGION_COORD_LIMIT;
        if let Some(e) = Region::ellipse(RRect::new(-l, -l, l, l)) {
            assert!(e.rect_count() <= MAX_REGION_RECTS);
        }
        let flat = Region::ellipse(RRect::new(-l, 0, l, 100)).unwrap();
        assert!(flat.contains(0, 50) && !flat.contains(-l, 0));
    }

    #[test]
    fn rectangles_exclude_their_right_and_top_edges() {
        let reg = Region::rect(r(10, 20, 30, 25));
        assert!(reg.contains(10, 20));
        assert!(reg.contains(29, 24));
        assert!(!reg.contains(30, 24) && !reg.contains(29, 25));
        assert_eq!(reg.bounds(), Some(r(10, 20, 30, 25)));
        assert_eq!(reg.complexity(), Complexity::Rect);
        assert_eq!(Region::rect(r(5, 5, 5, 9)).complexity(), Complexity::Null);
    }

    #[test]
    fn overlapping_rectangles_are_joined_into_bands() {
        let reg = Region::from_rects(&[r(0, 0, 10, 10), r(5, 5, 15, 15)]).unwrap();
        assert_eq!(pels(&reg), 100 + 100 - 25);
        assert_eq!(reg.rect_count(), 3, "bottom, middle, top bands");
        assert_eq!(reg.complexity(), Complexity::Complex);
        // Side by side rectangles of the same height are one.
        let one = Region::from_rects(&[r(0, 0, 5, 5), r(5, 0, 9, 5)]).unwrap();
        assert_eq!(one, Region::rect(r(0, 0, 9, 5)));
        // Stacked rectangles of the same width too.
        let one = Region::from_rects(&[r(0, 0, 5, 5), r(0, 5, 5, 9)]).unwrap();
        assert_eq!(one, Region::rect(r(0, 0, 5, 9)));
    }

    #[test]
    fn set_operations() {
        let a = Region::rect(r(0, 0, 10, 10));
        let b = Region::rect(r(5, 0, 15, 10));
        assert_eq!(Region::combine(&a, &b, SetOp::Or).unwrap(), Region::rect(r(0, 0, 15, 10)));
        assert_eq!(Region::combine(&a, &b, SetOp::And).unwrap(), Region::rect(r(5, 0, 10, 10)));
        assert_eq!(Region::combine(&a, &b, SetOp::Diff).unwrap(), Region::rect(r(0, 0, 5, 10)));
        let x = Region::combine(&a, &b, SetOp::Xor).unwrap();
        assert_eq!(x, Region::from_rects(&[r(0, 0, 5, 10), r(10, 0, 15, 10)]).unwrap());
        assert_eq!(Region::combine(&a, &b, SetOp::Copy).unwrap(), a);
        // A hole.
        let hole = Region::combine(&a, &Region::rect(r(3, 3, 7, 7)), SetOp::Diff).unwrap();
        assert_eq!(pels(&hole), 84);
        assert!(!hole.contains(5, 5) && hole.contains(2, 5) && hole.contains(5, 8));
        assert!(Region::combine(&hole, &hole, SetOp::Xor).unwrap().is_empty());
    }

    #[test]
    fn rects_are_listed_in_the_requested_order() {
        let reg = Region::from_rects(&[r(0, 0, 2, 2), r(4, 0, 6, 2), r(0, 4, 2, 6)]).unwrap();
        let tl = reg.rects(RectOrder::LeftRightTopBottom);
        assert_eq!(tl, vec![r(0, 4, 2, 6), r(0, 0, 2, 2), r(4, 0, 6, 2)]);
        let rb = reg.rects(RectOrder::RightLeftBottomTop);
        assert_eq!(rb, vec![r(4, 0, 6, 2), r(0, 0, 2, 2), r(0, 4, 2, 6)]);
    }

    #[test]
    fn overlap_and_offset() {
        let reg = Region::rect(r(0, 0, 10, 10));
        assert_eq!(reg.overlap(r(2, 2, 5, 5)), Overlap::Inside);
        assert_eq!(reg.overlap(r(8, 8, 12, 12)), Overlap::Partial);
        assert_eq!(reg.overlap(r(10, 0, 12, 5)), Overlap::Outside);
        let mut m = reg.clone();
        m.offset(5, -3);
        assert_eq!(m, Region::rect(r(5, -3, 15, 7)));
        // Saturates at the coordinate limit instead of overflowing.
        m.offset(i32::MAX, i32::MAX);
        assert!(m.is_empty(), "squeezed to nothing at the limit: {m:?}");
        let mut inf = Region::infinite();
        inf.offset(-5, 0);
        assert!(inf.contains(0, 0));
    }

    /// Round seven: the frame by doubling holds the pels the transposing
    /// one did, for regions of holes and stairs and every thickness.
    #[test]
    fn the_frame_by_doubling_is_the_transposed_frame() {
        fn reference(reg: &Region, cx: i32, cy: i32) -> Region {
            let inner = reg.eroded_x(cx).transposed().unwrap().eroded_x(cy).transposed().unwrap();
            Region::combine(reg, &inner, SetOp::Diff).unwrap()
        }
        let mut seed = 0x9E37_79B9_u32;
        let mut next = |m: i32| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (seed >> 8) as i32 % m };
        for case in 0..200 {
            let rects: Vec<RRect> = (0..1 + next(6)).map(|_| {
                let (x, y) = (next(40), next(40));
                r(x, y, x + 1 + next(25), y + 1 + next(25))
            }).collect();
            let reg = Region::from_rects(&rects).unwrap();
            let (cx, cy) = (next(9), next(9));
            assert_eq!(reg.frame(cx, cy).unwrap(), reference(&reg, cx, cy), "case {case}: {rects:?} by {cx}, {cy}");
        }
    }

    /// Round seven: framing a tall region of many bands is quick (the
    /// `gpi_region` fuzz target's slow input took about two minutes).
    #[test]
    fn framing_a_tall_region_of_many_bands_is_quick() {
        let triangle = [(-3000, -3000), (3000, -3000), (0, 3000)];
        let reg = Region::from_figures(&[(&triangle[..], true)], Some(FillRule::Alternate), 0).unwrap();
        assert!(reg.rect_count() > 5000, "{}", reg.rect_count());
        let start = std::time::Instant::now();
        let f = reg.frame(2, 2).unwrap();
        assert!(f.contains(0, 2995) && f.contains(-2999, -2999) && !f.contains(0, 0));
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "{:?}", start.elapsed());
    }

    /// Round seven: rectangles joined by halves make the region the sweep
    /// made, overlapping, touching, apart, and past the bound alike.
    #[test]
    fn rectangles_joined_by_halves_are_the_sweeps_region() {
        let mut seed = 0x1234_5678_u32;
        let mut next = |m: i32| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (seed >> 8) as i32 % m };
        for case in 0..300 {
            let rects: Vec<RRect> = (0..next(40)).map(|_| {
                let (x, y) = (next(60) - 30, next(60) - 30);
                r(x, y, x + next(30) - 3, y + next(30) - 3)
            }).collect();
            assert_eq!(Region::from_rects(&rects), Region::from_rects_by_sweep(&rects), "case {case}: {rects:?}");
        }
        // Past MAX_REGION_RECTS: a staircase of single pels.
        let stairs: Vec<RRect> = (0..MAX_REGION_RECTS as i32 + 1).map(|i| r(2 * i, i, 2 * i + 1, i + 1)).collect();
        assert_eq!(Region::from_rects(&stairs), None);
        assert_eq!(Region::from_rects(&stairs[1..]).map(|g| g.rect_count()), Some(MAX_REGION_RECTS));
    }

    /// Round seven: 16 000 tall rectangles a row apart (a region of nine)
    /// are joined quickly; the sweep took 46 s in a debug build.
    #[test]
    fn many_staggered_rectangles_are_joined_quickly() {
        let rects: Vec<RRect> = (0..16_000).map(|i| r(i % 7, i, 10 + i % 5, i + 16_000)).collect();
        let start = std::time::Instant::now();
        let reg = Region::from_rects(&rects).unwrap();
        assert!(reg.rect_count() <= 16, "{}", reg.rect_count());
        assert!(reg.contains(0, 0) && reg.contains(13, 31_000) && !reg.contains(14, 5));
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "{:?}", start.elapsed());
    }

    #[test]
    fn frame_traces_the_inside_of_the_boundary() {
        let reg = Region::rect(r(0, 0, 10, 8));
        let f = reg.frame(2, 1).unwrap();
        // 10×8 less the 6×6 inside.
        assert_eq!(pels(&f), 80 - 36);
        assert!(f.contains(0, 4) && f.contains(1, 4) && !f.contains(2, 4));
        assert!(f.contains(5, 0) && !f.contains(5, 1) && f.contains(5, 7));
        // Too thick: everything is frame.
        assert_eq!(reg.frame(20, 20).unwrap(), reg);
        assert_eq!(reg.frame(0, 0).unwrap(), Region::empty());
    }

    #[test]
    fn too_many_rectangles_fail() {
        let rects: Vec<RRect> = (0..(MAX_REGION_RECTS as i32 + 1)).map(|i| r(2 * i, 0, 2 * i + 1, 1)).collect();
        assert!(Region::from_rects(&rects).is_none());
    }

    #[test]
    fn the_band_sweep_matches_the_union_pel_for_pel() {
        // Code review 2026-12-04: the builders recounted every rectangle
        // after each band and `from_rects` filtered every rectangle for
        // each band (both quadratic); `from_rects` is now a sweep with a
        // running count. It must still give the plain union.
        let mut seed = 0x2545_F491_u32;
        let mut rnd = |n: i32| {
            seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5;
            (seed % n as u32) as i32
        };
        for _ in 0..200 {
            let rects: Vec<RRect> = (0..rnd(12)).map(|_| {
                let (x, y) = (rnd(20), rnd(20));
                r(x, y, x + rnd(8), y + rnd(8))
            }).collect();
            let reg = Region::from_rects(&rects).unwrap();
            for y in -1..30 {
                for x in -1..30 {
                    let inside = rects.iter().any(|q| q.x0 <= x && x < q.x1 && q.y0 <= y && y < q.y1);
                    assert_eq!(reg.contains(x, y), inside, "({x}, {y}) of {rects:?}");
                }
            }
            // The canonical form: as if built rectangle by rectangle.
            let folded = rects.iter().fold(Region::empty(), |acc, q| Region::combine(&acc, &Region::rect(*q), SetOp::Or).unwrap());
            assert_eq!(reg, folded);
        }
        // As many bands as allowed, each its own rectangle (a staircase).
        let stairs: Vec<RRect> = (0..MAX_REGION_RECTS as i32).map(|i| r(i, i, i + 2, i + 1)).collect();
        assert_eq!(Region::from_rects(&stairs).unwrap().rect_count(), MAX_REGION_RECTS);
        let rows: Vec<Vec<(i32, i32)>> = (0..MAX_REGION_RECTS as i32 + 1).map(|i| vec![(i, i + 2)]).collect();
        assert!(Region::from_rows(0, rows).is_none());
    }

    #[test]
    fn winding_and_alternate_rules_differ_on_overlapping_loops() {
        // Two overlapping squares drawn in the same direction.
        let a = [(0, 0), (10, 0), (10, 10), (0, 10)];
        let b = [(5, 5), (15, 5), (15, 15), (5, 15)];
        let figs = [(&a[..], true), (&b[..], true)];
        let alt = Region::from_figures(&figs, Some(FillRule::Alternate), 0).unwrap();
        let wind = Region::from_figures(&figs, Some(FillRule::Winding), 0).unwrap();
        assert!(!alt.contains(7, 7), "the overlap is outside with alternate");
        assert!(wind.contains(7, 7), "and inside with winding");
        assert!(alt.contains(2, 2) && wind.contains(12, 12));
        // With the boundary, the top and right edges are in.
        let incl = Region::from_figures(&figs[..1], Some(FillRule::Alternate), 1).unwrap();
        assert_eq!(incl, Region::rect(r(0, 0, 11, 11)));
        let excl = Region::from_figures(&figs[..1], Some(FillRule::Alternate), 0).unwrap();
        assert_eq!(excl, Region::rect(r(0, 1, 10, 11)), "the top and left edges, not the bottom and right");
    }

    /// Code review 2026-12-08: a comb of many teeth across the raster, or
    /// a brush as wide as `u32` allows, took several GB while it was
    /// converted; both are bounded now (the result is too complex, or a
    /// region).
    #[test]
    fn hostile_shapes_are_bounded_while_converted() {
        let l = RASTER_LIMIT;
        let mut comb = Vec::new();
        for i in 0..10_000 {
            let x = -l + 3 * i;
            comb.extend([(x, -l), (x + 1, l), (x + 2, -l)]);
        }
        assert_eq!(Region::from_figures(&[(&comb[..], true)], Some(FillRule::Alternate), 0), None);
        let line = [(0, 0), (100, 0)];
        let wide = Region::from_figures(&[(&line[..], false)], None, 0x7FFF_FFFF);
        if let Some(r) = wide {
            let b = r.bounds().unwrap();
            assert!(b.y1 - b.y0 <= MAX_BOUNDARY as i32 + 2, "{b:?}");
        }
    }

    /// Round seven P8: the brush swept by row runs covers the pels of a
    /// square per pel of the walk, as before, for brushes even and odd,
    /// edges in every direction, clipped or not.
    #[test]
    fn a_swept_brush_covers_a_square_per_pel() {
        // The conversion before row runs, as the reference.
        fn squares(figs: &[(&[(i32, i32)], bool)], w: i32) -> Region {
            let (lo, hi) = (-(w - 1) / 2, w / 2);
            let bounds = (-RASTER_LIMIT - w, -RASTER_LIMIT - w, RASTER_LIMIT + w, RASTER_LIMIT + w);
            // A span per pel and row of the brush, as before.
            let base = -RASTER_LIMIT - w;
            let mut rows = vec![Vec::new(); (2 * (RASTER_LIMIT + w) + 1) as usize];
            for (pts, closed) in figs {
                for seg in outline_segments(pts, *closed) {
                    walk_segment(seg, bounds, |x, y| {
                        for row in y + lo..=y + hi { rows[(row - base) as usize].push((x + lo, x + hi + 1)); }
                    });
                }
            }
            Region::from_rows(base, rows).unwrap()
        }
        let mut seed = 0x2545_F491_u32;
        let mut next = |m: i32| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (seed >> 8) as i32 % m };
        for case in 0..300 {
            let n = 1 + next(5) as usize;
            // Every tenth runs past the raster's limits, across few rows
            // (a region of a row a band).
            let span = if case % 10 == 0 { 40_000 } else { 60 };
            let pts: Vec<(i32, i32)> = (0..n).map(|_| (next(span) - span / 2, next(60) - 30)).collect();
            let w = 1 + next(9);
            let figs = [(&pts[..], case % 2 == 0)];
            let got = Region::from_figures(&figs, None, w as u32).unwrap();
            // The reference clamps no coordinates: the long cases compare
            // within the raster's limits.
            let clamped: Vec<(i32, i32)> = pts.iter()
                .map(|&(x, y)| (x.clamp(-RASTER_LIMIT, RASTER_LIMIT), y.clamp(-RASTER_LIMIT, RASTER_LIMIT))).collect();
            assert_eq!(got, squares(&[(&clamped[..], case % 2 == 0)], w), "case {case}: {pts:?}, brush {w}");
        }
    }

    /// Round seven P8: a wide brush along long edges is cheap by row runs
    /// (before, a span per pel of the edge and row of the brush: 4 edges
    /// of 30 000 pels with a 1000-pel brush took 120 M, past
    /// `MAX_RASTER_STEPS`, and failed).
    #[test]
    fn a_wide_brush_along_long_edges_converts() {
        let square = [(-15_000, -15_000), (15_000, -15_000), (15_000, 15_000), (-15_000, 15_000)];
        let reg = Region::from_figures(&[(&square[..], true)], None, 1000).expect("converted");
        assert_eq!(reg.bounds(), Some(r(-15_499, -15_499, 15_501, 15_501)));
        assert!(reg.contains(-15_000, 0) && reg.contains(15_400, 15_400) && !reg.contains(0, 0));
    }

    #[test]
    fn scan_row_follows_the_rule() {
        let segs = fill_segments([&[(0, 0), (10, 0), (10, 10), (0, 10)][..]].into_iter());
        let mut out = Vec::new();
        scan_row(&segs, FillRule::Alternate, Edges::Centres, 5, &mut out);
        assert_eq!(out, vec![(0, 10)]);
        scan_row(&segs, FillRule::Alternate, Edges::Centres, 10, &mut out);
        assert!(out.is_empty(), "the top edge is not crossed");
        scan_row(&segs, FillRule::Alternate, Edges::TopLeft, 10, &mut out);
        assert_eq!(out, vec![(0, 9)], "the top edge, not the right one");
        scan_row(&segs, FillRule::Alternate, Edges::TopLeft, 0, &mut out);
        assert!(out.is_empty(), "nor the bottom one");
    }
}
