// SPDX-License-Identifier: GPL-3.0-or-later
//! GPI regions (`src/gui/region.rs`, ADR-0191 rule 5): a program builds
//! regions from rectangles and figures with coordinates of its choosing,
//! and combines them. Nothing may panic or run unbounded, and a combined
//! region must hold exactly the pels its operation keeps of its two
//! operands.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/gui/region.rs"]
#[allow(dead_code)]
mod region;

use region::{FillRule, RRect, Region, SetOp};

/// Little-endian values off the front of the input.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn u8(&mut self) -> Option<u8> {
        let (&b, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(b)
    }
    fn i32(&mut self) -> Option<i32> {
        let v = self.0.get(..4)?;
        let v = i32::from_le_bytes(v.try_into().ok()?);
        self.0 = &self.0[4..];
        Some(v)
    }
    /// A coordinate, mostly small so that operands overlap.
    fn coord(&mut self) -> Option<i32> {
        let v = self.i32()?;
        Some(if v & 1 == 0 { (v >> 1) % 64 } else { v >> 1 })
    }
}

const OPS: [SetOp; 5] = [SetOp::Or, SetOp::Copy, SetOp::Xor, SetOp::And, SetOp::Diff];

fn region(b: &mut Bytes) -> Option<Region> {
    match b.u8()? % 3 {
        0 => {
            let n = usize::from(b.u8()? % 8);
            let mut rects = Vec::new();
            for _ in 0..n {
                rects.push(RRect { x0: b.coord()?, y0: b.coord()?, x1: b.coord()?, y1: b.coord()? });
            }
            Region::from_rects(&rects)
        }
        1 => {
            let n = usize::from(b.u8()? % 12);
            let mut pts = Vec::new();
            for _ in 0..n { pts.push((b.coord()?, b.coord()?)); }
            let rule = match b.u8()? % 3 { 0 => None, 1 => Some(FillRule::Alternate), _ => Some(FillRule::Winding) };
            let boundary = u32::from(b.u8()? % 6);
            let closed = b.u8()? & 1 == 0;
            Region::from_figures(&[(&pts, closed)], rule, boundary)
        }
        _ => Some(Region::rect(RRect { x0: b.coord()?, y0: b.coord()?, x1: b.coord()?, y1: b.coord()? })),
    }
}

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes(data);
    let (Some(a), Some(c)) = (region(&mut b), region(&mut b)) else { return };
    let Some(op) = b.u8() else { return };
    let op = OPS[usize::from(op) % OPS.len()];
    let Some(r) = Region::combine(&a, &c, op) else { return };
    // Pels around both operands: each kept or not as the operation says.
    for _ in 0..16 {
        let (Some(x), Some(y)) = (b.coord(), b.coord()) else { break };
        let want = match op {
            SetOp::Or => a.contains(x, y) || c.contains(x, y),
            SetOp::Copy => a.contains(x, y),
            SetOp::Xor => a.contains(x, y) != c.contains(x, y),
            SetOp::And => a.contains(x, y) && c.contains(x, y),
            SetOp::Diff => a.contains(x, y) && !c.contains(x, y),
        };
        assert_eq!(r.contains(x, y), want, "{op:?} at ({x}, {y})");
    }
    if let Some(bounds) = r.bounds() {
        for rect in r.rects(region::RectOrder::LeftRightTopBottom) {
            assert!(rect.x0 >= bounds.x0 && rect.x1 <= bounds.x1 && rect.y0 >= bounds.y0 && rect.y1 <= bounds.y1);
        }
    }
    let mut moved = r.clone();
    moved.offset(3, -5);
    let _ = moved.frame(2, 2);
});
