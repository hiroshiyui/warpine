// SPDX-License-Identifier: GPL-3.0-or-later
//! Readable text over a background of the user's or a program's choice
//! (ADR-0208): WCAG 2.2's relative luminance and contrast ratio, and the
//! choice of a text colour, or of an outline around text that keeps its
//! colour, over the pels behind it.
//!
//! The definitions are WCAG 2.2's (<https://www.w3.org/TR/WCAG22/#dfn-relative-luminance>,
//! <https://www.w3.org/TR/WCAG22/#dfn-contrast-ratio>); the minimums are
//! success criteria 1.4.3 (4.5:1 for text, 3:1 for large text) and 1.4.11
//! (3:1 for the parts of controls). Warpine's own choices (ADR-0208,
//! unverified): the pels behind a line of text are judged by their 2nd and
//! 98th luminance percentiles, so a few anti-aliased or stray pels do not
//! decide; a text colour Warpine may change becomes black or white; when
//! neither reaches the minimum, or the colour was set explicitly, the text
//! keeps its colour and gets an outline in black or white.

#![forbid(unsafe_code)]

/// WCAG 1.4.3's minimum contrast of text.
pub const TEXT_MIN_RATIO: f32 = 4.5;
/// WCAG 1.4.3's minimum for large text, and 1.4.11's for the parts of
/// controls (focus marks, check marks, borders).
pub const LARGE_MIN_RATIO: f32 = 3.0;
/// Large text: 18 points, or 14 points bold, in pels at 96 pels an inch
/// (WCAG's "large scale" text; the pel sizes are Warpine's reading).
pub const LARGE_TEXT_PX: u32 = 24;
pub const LARGE_BOLD_TEXT_PX: u32 = 19;
/// Black and white (0xRRGGBB).
pub const BLACK: u32 = 0x00_0000;
pub const WHITE: u32 = 0xFF_FFFF;
/// The percentiles of the pels' luminance taken as their range.
const LOW_PERCENTILE: usize = 2;
const HIGH_PERCENTILE: usize = 98;

/// The relative luminance of `rgb` (0xRRGGBB), 0 for black to 1 for white.
pub fn luminance(rgb: u32) -> f32 {
    let channel = |shift: u32| {
        let c = ((rgb >> shift) & 0xFF) as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
}

/// The contrast ratio of two relative luminances, 1 to 21.
pub fn ratio_of(l1: f32, l2: f32) -> f32 {
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

/// The contrast ratio of two colours.
pub fn ratio(a: u32, b: u32) -> f32 {
    ratio_of(luminance(a), luminance(b))
}

/// The range of luminance of the pels behind something, as two
/// luminances, the darkest first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub low: f32,
    pub high: f32,
}

impl Range {
    /// The range of one colour.
    pub fn of(rgb: u32) -> Range {
        let l = luminance(rgb);
        Range { low: l, high: l }
    }

    /// The range of `pels` (0xRRGGBB each, the high byte ignored) by their
    /// 2nd and 98th percentiles; `None` for no pels.
    pub fn of_pels(pels: impl IntoIterator<Item = u32>) -> Option<Range> {
        let mut l: Vec<f32> = pels.into_iter().map(|p| luminance(p & 0xFF_FFFF)).collect();
        if l.is_empty() { return None; }
        l.sort_by(f32::total_cmp);
        let at = |pct: usize| l[(l.len() - 1) * pct / 100];
        Some(Range { low: at(LOW_PERCENTILE), high: at(HIGH_PERCENTILE) })
    }

    /// The lowest contrast `rgb` has against any luminance in the range: 1
    /// when the range holds its luminance.
    pub fn worst_ratio(&self, rgb: u32) -> f32 {
        let l = luminance(rgb);
        if l >= self.low && l <= self.high { 1.0 } else if l < self.low { ratio_of(l, self.low) } else { ratio_of(l, self.high) }
    }
}

/// The minimum contrast for text of `px` pels, bold or not (1.4.3).
pub fn text_min_ratio(px: u32, bold: bool) -> f32 {
    if px >= LARGE_TEXT_PX || (bold && px >= LARGE_BOLD_TEXT_PX) { LARGE_MIN_RATIO } else { TEXT_MIN_RATIO }
}

/// How to draw text (or a mark) over a background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Readable {
    /// The colour to draw it in.
    pub color: u32,
    /// The outline to draw around it first, when it needs one.
    pub outline: Option<u32>,
}

/// How far text's outline reaches from its glyphs, in pels: two, so that
/// thin strokes (an icon's title over a wallpaper) stay apart from a busy
/// picture on every side (the user's request of 2026-12-18; one pel left
/// hairlines of the picture touching the glyphs).
pub const OUTLINE_PELS: i32 = 2;

/// Where the text is drawn in the outline's colour before it is drawn in
/// its own: every offset within [`OUTLINE_PELS`] of the glyphs, as a
/// rounded ring (the far corners left out), never the glyphs' own place.
pub fn outline_offsets() -> impl Iterator<Item = (i32, i32)> {
    let reach = OUTLINE_PELS * OUTLINE_PELS + 1;
    (-OUTLINE_PELS..=OUTLINE_PELS)
        .flat_map(|dy| (-OUTLINE_PELS..=OUTLINE_PELS).map(move |dx| (dx, dy)))
        .filter(move |&(dx, dy)| (dx, dy) != (0, 0) && dx * dx + dy * dy <= reach)
}

/// The outline colour for `color`: black or white, whichever contrasts
/// more with it.
pub fn outline_for(color: u32) -> u32 {
    if ratio(color, BLACK) >= ratio(color, WHITE) { BLACK } else { WHITE }
}

/// How to draw something of colour `color` over pels of `behind` that must
/// contrast by `min`: `color` when it does; else, when `explicit` is false
/// (a default colour Warpine may change), black or white if one of them
/// does against the whole range (the higher of the two); else `color`
/// with an outline.
pub fn readable(color: u32, behind: Range, min: f32, explicit: bool) -> Readable {
    if behind.worst_ratio(color) >= min {
        return Readable { color, outline: None };
    }
    if !explicit {
        let (b, w) = (behind.worst_ratio(BLACK), behind.worst_ratio(WHITE));
        let (best, r) = if b >= w { (BLACK, b) } else { (WHITE, w) };
        if r >= min {
            return Readable { color: best, outline: None };
        }
    }
    Readable { color, outline: Some(outline_for(color)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool { (a - b).abs() < 0.01 }

    #[test]
    fn black_on_white_is_twenty_one_to_one() {
        assert!(close(ratio(BLACK, WHITE), 21.0));
        assert!(close(ratio(WHITE, WHITE), 1.0));
        assert!(close(luminance(WHITE), 1.0) && close(luminance(BLACK), 0.0));
    }

    /// WCAG's well-known boundary: #767676 on white passes 4.5:1, #777777
    /// fails it.
    #[test]
    fn grey_767676_passes_and_777777_fails_on_white() {
        assert!(ratio(0x76_7676, WHITE) >= TEXT_MIN_RATIO, "{}", ratio(0x76_7676, WHITE));
        assert!(ratio(0x77_7777, WHITE) < TEXT_MIN_RATIO, "{}", ratio(0x77_7777, WHITE));
    }

    #[test]
    fn large_text_needs_three_to_one() {
        assert_eq!(text_min_ratio(16, false), TEXT_MIN_RATIO);
        assert_eq!(text_min_ratio(24, false), LARGE_MIN_RATIO);
        assert_eq!(text_min_ratio(19, true), LARGE_MIN_RATIO);
        assert_eq!(text_min_ratio(19, false), TEXT_MIN_RATIO);
    }

    #[test]
    fn a_default_colour_gives_way_to_black_or_white() {
        // Black text on navy: white.
        assert_eq!(readable(BLACK, Range::of(0x00_0080), TEXT_MIN_RATIO, false), Readable { color: WHITE, outline: None });
        // Black text on light grey stays.
        assert_eq!(readable(BLACK, Range::of(0xCC_CCCC), TEXT_MIN_RATIO, false), Readable { color: BLACK, outline: None });
    }

    /// The outline is two pels on every side, rounded at its corners.
    #[test]
    fn the_outline_reaches_two_pels_on_every_side() {
        let at: Vec<_> = outline_offsets().collect();
        assert_eq!(at.len(), 20);
        for side in [(2, 0), (-2, 0), (0, 2), (0, -2), (1, 1), (-2, 1), (1, -2)] { assert!(at.contains(&side), "{side:?}"); }
        assert!(!at.contains(&(0, 0)) && !at.contains(&(2, 2)) && !at.contains(&(-2, -2)) && !at.contains(&(3, 0)));
    }

    #[test]
    fn an_explicit_colour_is_kept_with_an_outline() {
        let r = readable(0x00_0080, Range::of(0x00_0040), TEXT_MIN_RATIO, true);
        assert_eq!(r, Readable { color: 0x00_0080, outline: Some(WHITE) });
    }

    /// Over a picture from black to white, no colour passes: the text keeps
    /// its colour and is outlined (the user's rule, 2026-12-17).
    #[test]
    fn a_busy_picture_keeps_the_colour_and_outlines_it() {
        let behind = Range::of_pels((0..=255u32).map(|v| v * 0x01_0101)).unwrap();
        let r = readable(BLACK, behind, TEXT_MIN_RATIO, false);
        assert_eq!(r, Readable { color: BLACK, outline: Some(WHITE) });
    }

    #[test]
    fn a_few_stray_pels_do_not_decide() {
        let mut pels = vec![WHITE; 200];
        pels[0] = BLACK;
        let behind = Range::of_pels(pels).unwrap();
        assert_eq!(readable(BLACK, behind, TEXT_MIN_RATIO, false).outline, None);
        assert_eq!(Range::of_pels(Vec::new()), None);
    }

    #[test]
    fn the_worst_ratio_is_one_inside_the_range() {
        let r = Range { low: luminance(BLACK), high: luminance(WHITE) };
        assert_eq!(r.worst_ratio(0x80_8080), 1.0);
    }
}
