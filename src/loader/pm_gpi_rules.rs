// SPDX-License-Identifier: GPL-3.0-or-later

//! What the *GPI Reference* says of every PMGPI call alike (ADR-0250):
//! which value it fails with, and where it may not be made (its appendix
//! *GPI Function Context*).

use std::collections::BTreeMap;
use std::sync::OnceLock;

use super::constants::{PMERR_INV_IN_RETAIN_MODE, PMERR_INV_MICROPS_FUNCTION, PMERR_INV_IN_AREA, PMERR_INV_IN_PATH, PMERR_INV_IN_SEG};
use super::pm_types::PresentationSpace;

/// `GPI_ALTERROR` and the `*_ERROR` values of -1.
const MINUS_ONE: u32 = -1i32 as u32;
/// `CLR_ERROR`, `RGB_ERROR`.
const MINUS_255: u32 = -255i32 as u32;

/// The calls that fail with -1 (all others with 0: FALSE, `GPI_ERROR`,
/// `RGN_ERROR` …).
const FAIL_WITH_MINUS_ONE: &[&str] = &[
    "DevEscape", "DevPostDeviceModes", "DevQueryHardcopyCaps",
    "GpiAnimatePalette", "GpiQueryAttrMode", "GpiQueryAttrs", "GpiQueryBackMix", "GpiQueryBitmapBits", "GpiQueryCharDirection",
    "GpiQueryCharMode", "GpiQueryCharSet", "GpiQueryClipRegion", "GpiQueryColorIndex", "GpiQueryDevice", "GpiQueryDrawControl",
    "GpiQueryFonts", "GpiQueryInitialSegmentAttrs", "GpiQueryKerningPairs",
    "GpiQueryLineEnd", "GpiQueryLineJoin", "GpiQueryLineType", "GpiQueryLineWidth", "GpiQueryLineWidthGeom",
    "GpiQueryLogColorTable", "GpiQueryMarker", "GpiQueryMarkerSet", "GpiQueryMetaFileLength", "GpiQueryMix",
    "GpiQueryNearestColor", "GpiQueryNumberSetIds", "GpiQueryPalette", "GpiQueryPaletteInfo", "GpiQueryPattern",
    "GpiQueryPatternSet", "GpiQueryPel", "GpiQueryRGBColor", "GpiQueryRealColors", "GpiQuerySegmentAttrs",
    "GpiQuerySegmentNames", "GpiQuerySegmentPriority", "GpiQueryStopDraw", "GpiSelectPalette", "GpiSetBitmap", "GpiSetBitmapBits",
];
const FAIL_WITH_MINUS_255: &[&str] = &["GpiQueryBackColor", "GpiQueryColor"];

/// What the call `name` of PM's returns when it fails.
pub fn failure_of(name: &str) -> u32 {
    if FAIL_WITH_MINUS_ONE.contains(&name) { MINUS_ONE } else if FAIL_WITH_MINUS_255.contains(&name) { MINUS_255 } else { 0 }
}

/// What call `ordinal` returns when it fails.
pub fn failure_value(ordinal: u32) -> u32 {
    static VALUES: OnceLock<BTreeMap<u32, u32>> = OnceLock::new();
    *VALUES.get_or_init(|| {
        super::descriptors::pm_dispatched("PMGPI").into_iter().flatten().map(|&(name, ordinal)| (ordinal, failure_of(name))).collect()
    }).get(&ordinal).unwrap_or(&0)
}

/// The calls a micro presentation space does not take: those whose pages list
/// `PMERR_INV_MICROPS_FUNCTION`.
const NOT_FOR_MICRO: &[&str] = &[
    "GpiAssociate", "GpiCallSegmentMatrix", "GpiCloseSegment", "GpiDeleteSegment", "GpiDeleteSegments",
    "GpiDrawChain", "GpiDrawDynamics", "GpiDrawFrom", "GpiDrawSegment", "GpiOpenSegment", "GpiPop",
    "GpiQueryDrawingMode", "GpiQueryInitialSegmentAttrs", "GpiQuerySegmentAttrs", "GpiQuerySegmentNames",
    "GpiQuerySegmentPriority", "GpiQuerySegmentTransformMatrix", "GpiQueryStopDraw", "GpiQueryViewingTransformMatrix",
    "GpiRemoveDynamics", "GpiSetAttrMode", "GpiSetDrawingMode", "GpiSetInitialSegmentAttrs", "GpiSetSegmentAttrs",
    "GpiSetSegmentPriority", "GpiSetSegmentTransformMatrix", "GpiSetStopDraw", "GpiSetViewingTransformMatrix",
];
/// The queries that are refused while the actual drawing mode is retain: what
/// they ask for is known only when the segment is drawn.
const NOT_WHILE_RETAINING: &[&str] = &[
    "GpiQueryArcParams", "GpiQueryAttrs", "GpiQueryBackColor", "GpiQueryBackMix", "GpiQueryCharAngle",
    "GpiQueryCharBox", "GpiQueryCharBreakExtra", "GpiQueryCharDirection", "GpiQueryCharExtra", "GpiQueryCharMode",
    "GpiQueryCharSet", "GpiQueryCharShear", "GpiQueryCharStringPos", "GpiQueryCharStringPosAt", "GpiQueryColor",
    "GpiQueryCurrentPosition", "GpiQueryDefCharBox", "GpiQueryLineEnd", "GpiQueryLineJoin", "GpiQueryLineType",
    "GpiQueryLineWidth", "GpiQueryLineWidthGeom", "GpiQueryMarker", "GpiQueryMarkerBox", "GpiQueryMarkerSet",
    "GpiQueryMix", "GpiQueryModelTransformMatrix", "GpiQueryPageViewport", "GpiQueryPattern",
    "GpiQueryPatternRefPoint", "GpiQueryPatternSet", "GpiQueryTextAlignment", "GpiQueryTextBox",
    "GpiQueryViewingLimits",
];
/// The calls no area definition may hold, but for those that say so themselves.
/// Where the table and *GpiBeginArea* disagree (`GpiSetColor`, the line
/// attributes …), the call is let through: the page names it.
const NOT_IN_AREA: &[&str] = &[
    "GpiBitBlt", "GpiCharString", "GpiCharStringAt", "GpiCharStringPos", "GpiCharStringPosAt",
    "GpiCombineRegion", "GpiCreateLogColorTable", "GpiCreateLogFont", "GpiCreateRegion", "GpiDeleteSetId",
    "GpiDestroyRegion", "GpiDrawChain", "GpiDrawDynamics", "GpiDrawFrom", "GpiDrawSegment", "GpiEqualRegion",
    "GpiErase", "GpiExcludeClipRectangle", "GpiFillPath", "GpiFrameRegion", "GpiImage", "GpiIntersectClipRectangle",
    "GpiMarker", "GpiModifyPath", "GpiOffsetClipRegion", "GpiOffsetRegion", "GpiOutlinePath", "GpiPaintRegion",
    "GpiPlayMetaFile", "GpiPolyMarker", "GpiPtInRegion", "GpiPtVisible", "GpiQueryBitmapBits",
    "GpiQueryCharDirection", "GpiRectInRegion", "GpiRectVisible", "GpiRemoveDynamics", "GpiRestorePS", "GpiSavePS",
    "GpiSelectPalette", "GpiSetBackColor", "GpiSetBackMix", "GpiSetBitmap", "GpiSetBitmapBits", "GpiSetCharAngle",
    "GpiSetCharBox", "GpiSetCharDirection", "GpiSetCharMode", "GpiSetCharSet", "GpiSetCharShear", "GpiSetClipPath",
    "GpiSetClipRegion", "GpiSetCp", "GpiSetDefaultViewMatrix", "GpiSetGraphicsField", "GpiSetLineWidthGeom",
    "GpiSetMarker", "GpiSetMarkerBox", "GpiSetMarkerSet", "GpiSetPS", "GpiSetPageViewport",
    "GpiSetPattern", "GpiSetPatternRefPoint", "GpiSetPatternSet", "GpiSetSegmentAttrs", "GpiSetTextAlignment",
    "GpiSetViewingTransformMatrix", "GpiStrokePath", "GpiTranslate",
];
/// The calls no path definition may hold, likewise.
const NOT_IN_PATH: &[&str] = &[
    "GpiBitBlt", "GpiCombineRegion", "GpiCreateLogColorTable", "GpiCreateRegion",
    "GpiDestroyRegion", "GpiDrawChain", "GpiDrawDynamics", "GpiDrawFrom", "GpiDrawSegment", "GpiEqualRegion",
    "GpiErase", "GpiExcludeClipRectangle", "GpiFillPath", "GpiFrameRegion", "GpiImage", "GpiIntersectClipRectangle",
    "GpiModifyPath", "GpiOffsetClipRegion", "GpiOffsetRegion", "GpiOutlinePath", "GpiPaintRegion", "GpiPlayMetaFile",
    "GpiPtInRegion", "GpiPtVisible", "GpiQueryBitmapBits", "GpiRectInRegion", "GpiRectVisible", "GpiRemoveDynamics",
    "GpiRestorePS", "GpiSavePS", "GpiSetBackColor", "GpiSetBackMix", "GpiSetBitmap", "GpiSetBitmapBits",
    "GpiSetClipPath", "GpiSetClipRegion", "GpiSetDefaultViewMatrix", "GpiSetGraphicsField", "GpiSetLineWidthGeom",
    "GpiSetPS", "GpiSetPageViewport", "GpiSetPattern", "GpiSetPatternRefPoint", "GpiSetPatternSet",
    "GpiSetSegmentAttrs", "GpiSetViewingTransformMatrix", "GpiStrokePath", "GpiTranslate",
];

/// The calls that are not made in a segment and do not say so themselves.
const NOT_IN_SEGMENT: &[&str] = &["GpiPlayMetaFile"];

/// Where a call may not be made.
#[derive(Clone, Copy, Default)]
struct Places { micro: bool, segment: bool, retaining: bool, area: bool, path: bool }

/// The error of call `ordinal` for being made in `ps` as it is now: not one
/// a micro presentation space takes, not in a segment, not while the segment
/// only keeps, or not inside an area or path. The drawing of a segment is not asked: its
/// elements are not calls.
pub fn refusal(ordinal: u32, ps: &PresentationSpace) -> Option<u32> {
    static PLACES: OnceLock<BTreeMap<u32, Places>> = OnceLock::new();
    let not = PLACES.get_or_init(|| {
        super::descriptors::pm_dispatched("PMGPI").into_iter().flatten().map(|&(name, ordinal)| {
            let [micro, segment, retaining, area, path] = [NOT_FOR_MICRO, NOT_IN_SEGMENT, NOT_WHILE_RETAINING, NOT_IN_AREA, NOT_IN_PATH].map(|l| l.contains(&name));
            (ordinal, Places { micro, segment, retaining, area, path })
        }).collect()
    }).get(&ordinal)?;
    if not.micro && ps.is_micro() { return Some(PMERR_INV_MICROPS_FUNCTION); }
    if not.segment && ps.segments.is_open() { return Some(PMERR_INV_IN_SEG); }
    if not.retaining && !ps.segments.modes().1 { return Some(PMERR_INV_IN_RETAIN_MODE); }
    ps.outside_brackets().err().filter(|&e| not.area && e == PMERR_INV_IN_AREA || not.path && e == PMERR_INV_IN_PATH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::constants::{DM_RETAIN, GPIT_MICRO};
    use crate::loader::mutex_ext::MutexExt;

    #[test]
    fn calls_fail_with_what_their_pages_name() {
        let ordinal = |n: &str| super::super::descriptors::pm_dispatched("PMGPI").unwrap().iter().find(|&&(name, _)| name == n).unwrap().1;
        assert_eq!(failure_value(ordinal("GpiLine")), 0);
        assert_eq!(failure_value(ordinal("GpiQueryPel")), MINUS_ONE);
        assert_eq!(failure_value(ordinal("GpiQueryColor")), MINUS_255);
    }

    /// *GPI Function Context*: each call of the four lists is refused in the
    /// state it is listed for, with that error and its own failure value.
    #[test]
    fn calls_are_refused_where_the_context_table_says() {
        use crate::loader::pm_region::testing::{gpi, setup};
        let (l, _, hps) = setup();
        let of = |n: &str| super::super::descriptors::pm_dispatched("PMGPI").unwrap().iter().find(|&&(name, _)| name == n).unwrap().1;
        let refused = |list: &[&str], error: u32| for name in list {
            l.shared.pm_errors.take(0);
            let value = gpi(&l, of(name), &[hps, 0, 0, 0, 0, 0, 0, 0]);
            assert_eq!((value, l.shared.pm_errors.take(0) & 0xFFFF), (failure_of(name), error), "{name}");
        };
        let micro = |on: bool| {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let options = &mut wm.ps_map.get_mut(&hps).unwrap().coords.options;
            *options = if on { *options | GPIT_MICRO } else { *options & !GPIT_MICRO };
        };
        micro(true);
        refused(NOT_FOR_MICRO, PMERR_INV_MICROPS_FUNCTION);
        micro(false);
        gpi(&l, of("GpiSetDrawingMode"), &[hps, DM_RETAIN]);
        assert_eq!(gpi(&l, of("GpiOpenSegment"), &[hps, 1]), 1);
        refused(NOT_IN_SEGMENT, PMERR_INV_IN_SEG);
        refused(NOT_WHILE_RETAINING, PMERR_INV_IN_RETAIN_MODE);
        // An area only kept is one, too.
        let begun = |begin: &str, end: &str, error: u32, list: &[&str]| {
            assert_eq!(gpi(&l, of(begin), &[hps, 1]), 1, "{begin}");
            let retaining = !l.shared.window_mgr.lock_or_recover().ps_map[&hps].segments.modes().1;
            let list: Vec<&str> = list.iter().filter(|n| !retaining || !NOT_WHILE_RETAINING.contains(n) && !NOT_IN_SEGMENT.contains(n)).copied().collect();
            refused(&list, error);
            assert_eq!(gpi(&l, of(end), &[hps]), 1, "{end}");
        };
        begun("GpiBeginArea", "GpiEndArea", PMERR_INV_IN_AREA, NOT_IN_AREA);
        begun("GpiBeginPath", "GpiEndPath", PMERR_INV_IN_PATH, NOT_IN_PATH);
        assert_eq!(gpi(&l, of("GpiCloseSegment"), &[hps]), 1);
        begun("GpiBeginArea", "GpiEndArea", PMERR_INV_IN_AREA, NOT_IN_AREA);
        begun("GpiBeginPath", "GpiEndPath", PMERR_INV_IN_PATH, NOT_IN_PATH);
    }

    /// Every name of the lists is a call's.
    #[test]
    fn the_lists_name_calls() {
        let calls = super::super::descriptors::pm_dispatched("PMGPI").unwrap();
        for list in [FAIL_WITH_MINUS_ONE, FAIL_WITH_MINUS_255, NOT_FOR_MICRO, NOT_WHILE_RETAINING, NOT_IN_AREA, NOT_IN_PATH] {
            for name in list { assert!(calls.iter().any(|(n, _)| n == name), "{name}"); }
        }
        // What is asked of a presentation space: a call on a palette asks
        // the spaces it is selected in itself.
        for list in [NOT_FOR_MICRO, NOT_IN_SEGMENT, NOT_WHILE_RETAINING, NOT_IN_AREA, NOT_IN_PATH] {
            for name in list { assert!(calls.iter().any(|&(n, o)| n == *name && super::super::pm_gpi::takes_hps_first(o)), "{name}"); }
        }
    }
}
