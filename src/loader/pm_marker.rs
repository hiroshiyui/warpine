// SPDX-License-Identifier: GPL-3.0-or-later

//! Markers (PMGPI; the *GPI Guide*'s "Marker Primitives" and the *GPI
//! Reference*'s pages): `GpiMarker` (402) and `GpiPolyMarker` (416) draw
//! the current symbol of the current marker set, centred on each point.
//! The attributes are `pm_attrs.rs`'s.
//!
//! The symbols of the default set are drawn here, in the marker box, which
//! the device says it scales them to (`CAPS_SCALED_DEFAULT_MARKERS`); their
//! exact shapes are Warpine's (unverified). Another set is a logical font,
//! whose characters are drawn as high as the box: Warpine's fonts are all
//! outline fonts.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_area::Part;
use super::pm_attrs::{Attr, Prim};
use super::pm_element::{Element, Pt};
use super::pm_gpi::{Paint, PsTarget};
use super::Loader;
use crate::gui::font::{self, FontSpec};
use crate::gui::surface::{AreaFill, DrawOp, Pattern, Stroke, SOLID_LINE};
use crate::gui::region::{FillRule, RASTER_LIMIT};
use crate::gui::CjkRegion;

/// How wide and high a marker is by default, in pels (`CAPS_MARKER_WIDTH`
/// and `CAPS_MARKER_HEIGHT`; Warpine's choice): odd, so that it has a
/// middle.
pub const DEFAULT_MARKER_PELS: u32 = 9;
/// How many points the outline of a round symbol has.
const ROUND_POINTS: u32 = 16;

/// The outlines of a symbol about its centre, `(rx, ry)` pels from it to
/// the box's edges; whether they are filled.
fn symbol_figures(symbol: u32, (rx, ry): Pt) -> (Vec<(Vec<Pt>, bool)>, bool) {
    let plus = || [(vec![(-rx, 0), (rx, 0)], false), (vec![(0, -ry), (0, ry)], false)];
    let cross = || [(vec![(-rx, -ry), (rx, ry)], false), (vec![(-rx, ry), (rx, -ry)], false)];
    let diamond = || vec![(vec![(-rx, 0), (0, ry), (rx, 0), (0, -ry)], true)];
    let square = || vec![(vec![(-rx, -ry), (-rx, ry), (rx, ry), (rx, -ry)], true)];
    let round = |share: f64| {
        let at = |i: u32| {
            let (sin, cos) = (f64::from(i) * std::f64::consts::TAU / f64::from(ROUND_POINTS)).sin_cos();
            ((f64::from(rx) * share * cos).round() as i32, (f64::from(ry) * share * sin).round() as i32)
        };
        vec![((0..ROUND_POINTS).map(at).collect(), true)]
    };
    match symbol {
        MARKSYM_PLUS => (plus().into(), false),
        MARKSYM_DIAMOND => (diamond(), false),
        MARKSYM_SQUARE => (square(), false),
        MARKSYM_SIXPOINTSTAR => {
            let half = ry / 2;
            (vec![(vec![(0, -ry), (0, ry)], false), (vec![(-rx, -half), (rx, half)], false), (vec![(-rx, half), (rx, -half)], false)], false)
        }
        MARKSYM_EIGHTPOINTSTAR => (plus().into_iter().chain(cross()).collect(), false),
        MARKSYM_SOLIDDIAMOND => (diamond(), true),
        MARKSYM_SOLIDSQUARE => (square(), true),
        MARKSYM_DOT => (round(0.3), true),
        MARKSYM_SMALLCIRCLE => (round(0.5), false),
        MARKSYM_BLANK => (Vec::new(), false),
        // The default, and for a symbol the set does not have (unverified).
        _ => (cross().into(), false),
    }
}

/// What markers are drawn with.
struct Marker {
    symbol: u32,
    /// The logical font of the marker set, and the symbol's character in
    /// it; `None` for the default set.
    font: Option<(FontSpec, char)>,
    /// The box in pels.
    size: Pt,
}

impl Loader {
    /// GpiMarker, GpiPolyMarker; `None` for other ordinals.
    pub(super) fn handle_marker_call(&self, tid: u32, ordinal: u32, arg: &dyn Fn(u64) -> u32) -> Option<u32> {
        Some(match ordinal {
            402 => {
                // GpiMarker(HPS hps, PPOINTL pptlPoint) → LONG
                match self.read_counted_points(1, arg(8)) {
                    Ok(points) => self.element(tid, arg(4), Element::Markers(points)),
                    Err(code) => self.pm_fail_value(tid, code, GPI_ERROR),
                }
            }
            416 => {
                // GpiPolyMarker(HPS hps, LONG lCount, PPOINTL aptlPoints) → LONG
                match self.read_counted_points(arg(8) as i32, arg(12)) {
                    Ok(points) => self.element(tid, arg(4), Element::Markers(points)),
                    Err(code) => self.pm_fail_value(tid, code, GPI_ERROR),
                }
            }
            _ => return None,
        })
    }

    /// A marker at each of `points`; the current position ends at the last.
    pub(super) fn draw_markers(&self, hps: u32, points: &[Pt]) -> Result<(), u32> {
        let Some(&last) = points.last() else { return Ok(()) };
        // In a path a marker starts a new figure and adds nothing: the
        // default symbols are no outlines.
        match self.figure_part(hps, Part::Move) {
            Some(added) => added?,
            None => {
                let t = self.ps_target(hps).ok_or(PMERR_INV_HPS)?;
                let marker = self.marker(hps, &t)?;
                for &p in points { self.draw_marker(&t, &marker, t.dev(p)); }
            }
        }
        self.set_current_pos(hps, last)
    }

    fn marker(&self, hps: u32, t: &PsTarget) -> Result<Marker, u32> {
        let cp = self.ps_codepage(hps);
        let wm = self.shared.window_mgr.lock_or_recover();
        let ps = wm.ps_map.get(&hps).ok_or(PMERR_INV_HPS)?;
        // A box that was set is in world coordinates.
        let size = match ps.attr_pair(Attr::MarkerBox) {
            (0, 0) => (DEFAULT_MARKER_PELS as i32, DEFAULT_MARKER_PELS as i32),
            (cx, cy) => {
                let pels = |v: i32| t.xform.width((v >> 16).saturating_abs()).clamp(1, RASTER_LIMIT);
                (pels(cx), pels(cy))
            }
        };
        let (set, symbol) = (ps.attr(Attr::MarkerSet), ps.attr(Attr::MarkerSymbol));
        let font = ps.log_fonts.get(&set).filter(|_| set != LCID_DEFAULT).map(|f| {
            let ch = super::codepage::cp_decode(&[symbol as u8], cp).chars().next().unwrap_or(' ');
            (FontSpec { px: font::clamp_px(size.1 as u32), cjk: CjkRegion::from_codepage(cp), ..f.font.spec }, ch)
        });
        Ok(Marker { symbol, font, size })
    }

    fn draw_marker(&self, t: &PsTarget, marker: &Marker, (x, y): Pt) {
        let Paint { color, back_color, mix, back_mix } = t.of(Prim::Marker);
        let r = ((marker.size.0 - 1) / 2, (marker.size.1 - 1) / 2);
        let at = |(dx, dy): Pt| (x.saturating_add(dx), y.saturating_add(dy));
        if let Some(mix) = back_mix {
            let ((x1, y1), (x2, y2)) = (at((-r.0, -r.1)), at(r));
            self.draw_ps(t, DrawOp::Box { x1, y1, x2, y2, color: back_color, fill: true, mix });
        }
        if let Some((font, ch)) = marker.font {
            let m = font::metrics(font);
            let (x, y) = at((-(font::char_advance(ch, font) / 2.0).round() as i32, -(m.ascent - m.descent) / 2));
            if t.bounded { self.add_bounds(t.hps, (at((-r.0, 0)).0, at((0, -r.1)).1, at((r.0, 0)).0, at((0, r.1)).1)); }
            self.draw_ps(t, DrawOp::TextFont { x, y, text: ch.to_string(), color, font, mix });
            return;
        }
        let (figures, filled) = symbol_figures(marker.symbol, r);
        if figures.is_empty() { return; }
        // All of a symbol's lines in one operation: a pel two of them share
        // is painted once.
        self.draw_ps(t, DrawOp::Figures {
            figures: figures.into_iter().map(|(points, closed)| (points.into_iter().map(at).collect(), closed)).collect(),
            rule: filled.then_some(FillRule::Alternate),
            boundary: u32::from(filled),
            fill: filled.then(|| AreaFill { pattern: Pattern::solid(color), mix, back_mix: None }),
            stroke: (!filled).then_some(Stroke { width: 1, style: SOLID_LINE, color, mix }),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbols_fill_the_box_and_no_more() {
        for symbol in (MARKSYM_CROSS..=MARKSYM_SMALLCIRCLE).chain([MARKSYM_BLANK]) {
            let (figures, filled) = symbol_figures(symbol, (4, 4));
            assert_eq!(figures.is_empty(), symbol == MARKSYM_BLANK, "{symbol}");
            assert_eq!(filled, matches!(symbol, MARKSYM_SOLIDDIAMOND | MARKSYM_SOLIDSQUARE | MARKSYM_DOT), "{symbol}");
            assert!(figures.iter().flat_map(|(p, _)| p).all(|&(x, y)| x.abs() <= 4 && y.abs() <= 4), "{symbol}");
        }
    }
}
