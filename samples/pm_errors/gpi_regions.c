/* SPDX-License-Identifier: GPL-3.0-or-later */
/* gpi_regions.c - the errors of the calls on regions and clipping. */
#include "gpi.h"

/* No such region, or the one that clips a space: the same for every call. */
#define NEITHER(call, no_region, clips) \
    P(call, PMERR_INV_HRGN, "no such region", no_region); \
    P(call, PMERR_REGION_IS_CLIP_REGION, "it clips a space", clips)

static void on_regions(HRGN region, HRGN clip)
{
    RECTL rcl = { 0, 0, 5, 5 }, turned = { 5, 5, 0, 0 }, wide = { 0, 0, 0x20000000, 5 }, out[4];
    SIZEL thick = { 1, 1 };
    RGNRECT some = { 1, 4, 0, RECTDIR_LFRT_TOPBOT }, wrong = { 1, 4, 0, 9 };

    P(GpiCreateRegion, PMERR_INV_LENGTH_OR_COUNT, "a negative count", GpiCreateRegion(hps, -1, &rcl) == RGN_ERROR);
    P(GpiCreateRegion, PMERR_INV_COORDINATE, "no memory at the rectangles", GpiCreateRegion(hps, 1, NOWHERE) == RGN_ERROR);
    P(GpiCreateRegion, PMERR_INV_RECT, "a rectangle the wrong way round", GpiCreateRegion(hps, 1, &turned) == RGN_ERROR);
    P(GpiSetRegion, PMERR_INV_LENGTH_OR_COUNT, "a negative count", !GpiSetRegion(hps, region, -1, &rcl));
    P(GpiSetRegion, PMERR_INV_COORDINATE, "no memory at the rectangles", !GpiSetRegion(hps, region, 1, NOWHERE));
    P(GpiSetRegion, PMERR_INV_RECT, "a rectangle the wrong way round", !GpiSetRegion(hps, region, 1, &turned));
    NEITHER(GpiSetRegion, !GpiSetRegion(hps, BAD_HRGN, 1, &rcl), !GpiSetRegion(hps, clip, 1, &rcl));
    NEITHER(GpiDestroyRegion, !GpiDestroyRegion(hps, BAD_HRGN), !GpiDestroyRegion(hps, clip));
    P(GpiCombineRegion, PMERR_INV_REGION_MIX_MODE, "a way to combine them PM does not define", GpiCombineRegion(hps, region, region, region, 99) == RGN_ERROR);
    NEITHER(GpiCombineRegion, GpiCombineRegion(hps, region, BAD_HRGN, region, CRGN_OR) == RGN_ERROR, GpiCombineRegion(hps, region, clip, region, CRGN_OR) == RGN_ERROR);
    NEITHER(GpiEqualRegion, GpiEqualRegion(hps, region, BAD_HRGN) == EQRGN_ERROR, GpiEqualRegion(hps, region, clip) == EQRGN_ERROR);
    P(GpiOffsetRegion, PMERR_INV_COORDINATE, "no memory at the distance", !GpiOffsetRegion(hps, region, NOWHERE));
    NEITHER(GpiOffsetRegion, !GpiOffsetRegion(hps, BAD_HRGN, &origin), !GpiOffsetRegion(hps, clip, &origin));
    P(GpiPtInRegion, PMERR_INV_COORDINATE, "no memory at the point", GpiPtInRegion(hps, region, NOWHERE) == PRGN_ERROR);
    NEITHER(GpiPtInRegion, GpiPtInRegion(hps, BAD_HRGN, &origin) == PRGN_ERROR, GpiPtInRegion(hps, clip, &origin) == PRGN_ERROR);
    P(GpiRectInRegion, PMERR_INV_COORDINATE, "no memory at the rectangle", GpiRectInRegion(hps, region, NOWHERE) == RRGN_ERROR);
    P(GpiRectInRegion, PMERR_INV_RECT, "a rectangle the wrong way round", GpiRectInRegion(hps, region, &turned) == RRGN_ERROR);
    NEITHER(GpiRectInRegion, GpiRectInRegion(hps, BAD_HRGN, &rcl) == RRGN_ERROR, GpiRectInRegion(hps, clip, &rcl) == RRGN_ERROR);
    P(GpiQueryRegionBox, PMERR_INV_COORDINATE, "no memory for the box", GpiQueryRegionBox(hps, region, NOWHERE) == RGN_ERROR);
    NEITHER(GpiQueryRegionBox, GpiQueryRegionBox(hps, BAD_HRGN, &rcl) == RGN_ERROR, GpiQueryRegionBox(hps, clip, &rcl) == RGN_ERROR);
    P(GpiQueryRegionRects, PMERR_INV_REGION_CONTROL, "a rectangle to start with of 0, no room, or an order PM does not define", !GpiQueryRegionRects(hps, region, NULL, &wrong, out));
    P(GpiQueryRegionRects, PMERR_INV_COORDINATE, "bounds past 28 bits, no memory at them, or none for the rectangles", !GpiQueryRegionRects(hps, region, &wide, &some, out));
    P(GpiQueryRegionRects, PMERR_INV_RECT, "bounds the wrong way round", !GpiQueryRegionRects(hps, region, &turned, &some, out));
    NEITHER(GpiQueryRegionRects, !GpiQueryRegionRects(hps, BAD_HRGN, NULL, &some, out), !GpiQueryRegionRects(hps, clip, NULL, &some, out));
    NEITHER(GpiPaintRegion, GpiPaintRegion(hps, BAD_HRGN) == GPI_ERROR, GpiPaintRegion(hps, clip) == GPI_ERROR);
    NEITHER(GpiFrameRegion, GpiFrameRegion(hps, BAD_HRGN, &thick) == GPI_ERROR, GpiFrameRegion(hps, clip, &thick) == GPI_ERROR);

    P(GpiFrameRegion, PMERR_INV_COORDINATE, "no memory at the thickness, or a negative one", ({ SIZEL thin = { -1, 1 }; GpiFrameRegion(hps, region, &thin) == GPI_ERROR; }));
    P(GpiCreateEllipticRegion, PMERR_INV_RECT, "a rectangle the wrong way round", GpiCreateEllipticRegion(hps, &turned) == RGN_ERROR);
    P(GpiCreateEllipticRegion, PMERR_INV_COORDINATE, "no memory at the rectangle", GpiCreateEllipticRegion(hps, NOWHERE) == RGN_ERROR);
    P(GpiCreateRoundRectRegion, PMERR_INV_COORDINATE, "no memory at the corner", GpiCreateRoundRectRegion(hps, NOWHERE, 1, 1) == RGN_ERROR);
    P(GpiCreateRoundRectRegion, PMERR_INV_BOX_ROUNDING_PARM, "a negative rounding", GpiCreateRoundRectRegion(hps, &some_points[2], -1, 1) == RGN_ERROR);
    P(GpiCreatePolygonRegion, PMERR_INV_LENGTH_OR_COUNT, "more than 4096 polygons, or more points than one shape holds", GpiCreatePolygonRegion(hps, 5000, NOWHERE, POLYGON_ALTERNATE) == RGN_ERROR);
    P(GpiCreatePolygonRegion, PMERR_INV_COORDINATE, "no memory at the polygons or their points", GpiCreatePolygonRegion(hps, 1, NOWHERE, POLYGON_ALTERNATE) == RGN_ERROR);
    P(GpiCreatePolygonRegion, PMERR_INV_AREA_CONTROL, "an option PM does not define", ({ POLYGON p = { 3, some_points }; GpiCreatePolygonRegion(hps, 1, &p, 0x1000) == RGN_ERROR; }));
}

static void clipping(void)
{
    RECTL rcl = { 0, 0, 5, 5 }, turned = { 5, 5, 0, 0 };
    HRGN old;
    P(GpiSetClipRegion, PMERR_INV_HRGN, "no such region", GpiSetClipRegion(hps, BAD_HRGN, &old) == RGN_ERROR);
    P(GpiSetClipRegion, PMERR_INVALID_PARAMETERS, "no memory for the old one", GpiSetClipRegion(hps, NULLHANDLE, NO_MEMORY) == RGN_ERROR);
    P(GpiExcludeClipRectangle, PMERR_INV_COORDINATE, "no memory at the rectangle", GpiExcludeClipRectangle(hps, NOWHERE) == RGN_ERROR);
    P(GpiExcludeClipRectangle, PMERR_INV_RECT, "a rectangle the wrong way round", GpiExcludeClipRectangle(hps, &turned) == RGN_ERROR);
    P(GpiIntersectClipRectangle, PMERR_INV_COORDINATE, "no memory at the rectangle", GpiIntersectClipRectangle(hps, NOWHERE) == RGN_ERROR);
    P(GpiIntersectClipRectangle, PMERR_INV_RECT, "a rectangle the wrong way round", GpiIntersectClipRectangle(hps, &turned) == RGN_ERROR);
    P(GpiOffsetClipRegion, PMERR_INV_COORDINATE, "no memory at the distance", GpiOffsetClipRegion(hps, NOWHERE) == RGN_ERROR);
    needs("a clip region", GpiIntersectClipRectangle(hps, &rcl) != RGN_ERROR);
    P(GpiQueryClipBox, PMERR_INV_COORDINATE, "no memory for the box", GpiQueryClipBox(hps, NOWHERE) == RGN_ERROR);
    P(GpiPtVisible, PMERR_INV_COORDINATE, "no memory at the point", GpiPtVisible(hps, NOWHERE) == PVIS_ERROR);
    P(GpiRectVisible, PMERR_INV_COORDINATE, "no memory at the rectangle", GpiRectVisible(hps, NOWHERE) == RVIS_ERROR);
    P(GpiRectVisible, PMERR_INV_RECT, "a rectangle the wrong way round", GpiRectVisible(hps, &turned) == RVIS_ERROR);
}

void gpi_regions(void)
{
    HRGN region = a_region(), clip = a_region(), old;
    needs("a region that clips", region != RGN_ERROR && clip != RGN_ERROR && GpiSetClipRegion(hps, clip, &old) != RGN_ERROR);
    on_regions(region, clip);
    GpiSetClipRegion(hps, NULLHANDLE, &old);
    P(GpiSetClipRegion, PMERR_HRGN_BUSY, "it clips another space", ({ HPS window = WinGetPS(client); GpiSetClipRegion(window, clip, &old); BOOL no = GpiSetClipRegion(hps, clip, &old) == RGN_ERROR; GpiSetClipRegion(window, NULLHANDLE, &old); WinReleasePS(window); no; }));
    clipping();
    GpiSetClipRegion(hps, NULLHANDLE, &old);
    GpiDestroyRegion(hps, old);
    needs("no region left", GpiDestroyRegion(hps, region) && GpiDestroyRegion(hps, clip));
}
