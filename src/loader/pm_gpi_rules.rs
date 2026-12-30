// SPDX-License-Identifier: GPL-3.0-or-later

//! What the *GPI Reference* says of every PMGPI call alike (ADR-0250):
//! which value it fails with.

use std::collections::BTreeMap;
use std::sync::OnceLock;

/// `GPI_ALTERROR` and the `*_ERROR` values of -1.
const MINUS_ONE: u32 = -1i32 as u32;
/// `CLR_ERROR`, `RGB_ERROR`.
const MINUS_255: u32 = -255i32 as u32;

/// The calls that fail with -1 (all others with 0: FALSE, `GPI_ERROR`,
/// `RGN_ERROR` …).
const FAIL_WITH_MINUS_ONE: &[&str] = &[
    "GpiAnimatePalette", "GpiQueryAttrMode", "GpiQueryAttrs", "GpiQueryBackMix", "GpiQueryBitmapBits", "GpiQueryCharDirection",
    "GpiQueryCharMode", "GpiQueryCharSet", "GpiQueryClipRegion", "GpiQueryColorIndex", "GpiQueryDevice", "GpiQueryDrawControl",
    "GpiQueryFontAction", "GpiQueryFonts", "GpiQueryFullFontFileDescs", "GpiQueryInitialSegmentAttrs", "GpiQueryKerningPairs",
    "GpiQueryLineEnd", "GpiQueryLineJoin", "GpiQueryLineType", "GpiQueryLineWidth", "GpiQueryLineWidthGeom",
    "GpiQueryLogColorTable", "GpiQueryMarker", "GpiQueryMarkerSet", "GpiQueryMetaFileLength", "GpiQueryMix",
    "GpiQueryNearestColor", "GpiQueryNumberSetIds", "GpiQueryPalette", "GpiQueryPaletteInfo", "GpiQueryPattern",
    "GpiQueryPatternSet", "GpiQueryPel", "GpiQueryRGBColor", "GpiQueryRealColors", "GpiQuerySegmentAttrs",
    "GpiQuerySegmentNames", "GpiQuerySegmentPriority", "GpiQueryStopDraw", "GpiSelectPalette", "GpiSetBitmap", "GpiSetBitmapBits",
];
const FAIL_WITH_MINUS_255: &[&str] = &["GpiQueryBackColor", "GpiQueryColor"];

/// What call `ordinal` returns when it fails.
pub fn failure_value(ordinal: u32) -> u32 {
    static VALUES: OnceLock<BTreeMap<u32, u32>> = OnceLock::new();
    *VALUES.get_or_init(|| {
        let values = [(FAIL_WITH_MINUS_ONE, MINUS_ONE), (FAIL_WITH_MINUS_255, MINUS_255)];
        super::descriptors::pm_dispatched("PMGPI").into_iter().flatten().filter_map(|&(name, ordinal)| {
            let &(_, value) = values.iter().find(|(names, _)| names.contains(&name))?;
            Some((ordinal, value))
        }).collect()
    }).get(&ordinal).unwrap_or(&0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_fail_with_what_their_pages_name() {
        let ordinal = |n: &str| super::super::descriptors::pm_dispatched("PMGPI").unwrap().iter().find(|&&(name, _)| name == n).unwrap().1;
        assert_eq!(failure_value(ordinal("GpiLine")), 0);
        assert_eq!(failure_value(ordinal("GpiQueryPel")), MINUS_ONE);
        assert_eq!(failure_value(ordinal("GpiQueryColor")), MINUS_255);
    }
}
