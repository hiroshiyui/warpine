/* SPDX-License-Identifier: GPL-3.0-or-later */
/* gpi_figures.c - the errors of the calls that draw lines, arcs, markers,
 * areas and paths. */
#include "gpi.h"

#define ONE MAKEFIXED(1, 0)

static void lines(void)
{
    FIXED sharp[4] = { ONE, ONE, ONE, ONE }, wrong[4] = { ONE, -ONE, ONE, ONE };
    GpiMove(hps, &origin);

    P(GpiMove, PMERR_INV_COORDINATE, "no memory at the point", !GpiMove(hps, NOWHERE));
    P(GpiLine, PMERR_INV_COORDINATE, "no memory at the point", GpiLine(hps, NOWHERE) == GPI_ERROR);
    P(GpiPolyLine, PMERR_INV_LENGTH_OR_COUNT, "a negative count", GpiPolyLine(hps, -1, some_points) == GPI_ERROR);
    P(GpiPolyLine, PMERR_INV_COORDINATE, "no memory at the points", GpiPolyLine(hps, 2, NOWHERE) == GPI_ERROR);
    P(GpiPolyLineDisjoint, PMERR_INV_LENGTH_OR_COUNT, "a negative or odd count", GpiPolyLineDisjoint(hps, 3, some_points) == GPI_ERROR);
    P(GpiPolyLineDisjoint, PMERR_INV_COORDINATE, "no memory at the points", GpiPolyLineDisjoint(hps, 2, NOWHERE) == GPI_ERROR);
    P(GpiPolyFillet, PMERR_INV_LENGTH_OR_COUNT, "a negative count", GpiPolyFillet(hps, -1, some_points) == GPI_ERROR);
    P(GpiPolyFillet, PMERR_INV_COORDINATE, "no memory at the points", GpiPolyFillet(hps, 2, NOWHERE) == GPI_ERROR);
    P(GpiPolyFilletSharp, PMERR_INV_LENGTH_OR_COUNT, "a negative or odd count", GpiPolyFilletSharp(hps, 3, some_points, sharp) == GPI_ERROR);
    P(GpiPolyFilletSharp, PMERR_INV_COORDINATE, "no memory at the points", GpiPolyFilletSharp(hps, 4, NOWHERE, sharp) == GPI_ERROR);
    P(GpiPolyFilletSharp, PMERR_INV_SHARPNESS_PARM, "a negative sharpness, or no memory at them", GpiPolyFilletSharp(hps, 4, some_points, wrong) == GPI_ERROR);
    P(GpiPolySpline, PMERR_INV_LENGTH_OR_COUNT, "a count that is negative or no multiple of 3", GpiPolySpline(hps, 4, some_points) == GPI_ERROR);
    P(GpiPolySpline, PMERR_INV_COORDINATE, "no memory at the points", GpiPolySpline(hps, 3, NOWHERE) == GPI_ERROR);
    P(GpiPointArc, PMERR_INV_COORDINATE, "no memory at the points", GpiPointArc(hps, NOWHERE) == GPI_ERROR);
    P(GpiFullArc, PMERR_INV_ARC_CONTROL, "a control PM does not define", GpiFullArc(hps, 9, ONE) == GPI_ERROR);
    P(GpiFullArc, PMERR_INV_MULTIPLIER, "a negative multiplier, or one of 256 and more", GpiFullArc(hps, DRO_OUTLINE, -ONE) == GPI_ERROR && GpiFullArc(hps, DRO_OUTLINE, 256 * ONE) == GPI_ERROR);
    P(GpiPartialArc, PMERR_INV_COORDINATE, "no memory at the centre", GpiPartialArc(hps, NOWHERE, ONE, 0, ONE) == GPI_ERROR);
    P(GpiPartialArc, PMERR_INV_MULTIPLIER, "a negative multiplier, or one of 256 and more", GpiPartialArc(hps, &origin, -ONE, 0, ONE) == GPI_ERROR && GpiPartialArc(hps, &origin, 256 * ONE, 0, ONE) == GPI_ERROR);
    P(GpiPartialArc, PMERR_INV_ANGLE_PARM, "a negative angle", GpiPartialArc(hps, &origin, ONE, -ONE, ONE) == GPI_ERROR && GpiPartialArc(hps, &origin, ONE, 0, -ONE) == GPI_ERROR);
    P(GpiBox, PMERR_INV_BOX_CONTROL, "a control PM does not define", GpiBox(hps, 9, &some_points[2], 0, 0) == GPI_ERROR);
    P(GpiBox, PMERR_INV_COORDINATE, "no memory at the corner", GpiBox(hps, DRO_OUTLINE, NOWHERE, 0, 0) == GPI_ERROR);
    P(GpiBox, PMERR_INV_BOX_ROUNDING_PARM, "a negative rounding", GpiBox(hps, DRO_OUTLINE, &some_points[2], -1, 0) == GPI_ERROR);
    P(GpiMarker, PMERR_INV_COORDINATE, "no memory at the point", GpiMarker(hps, NOWHERE) == GPI_ERROR);
    P(GpiPolyMarker, PMERR_INV_LENGTH_OR_COUNT, "a negative count", GpiPolyMarker(hps, -1, some_points) == GPI_ERROR);
    P(GpiPolyMarker, PMERR_INV_COORDINATE, "no memory at the points", GpiPolyMarker(hps, 2, NOWHERE) == GPI_ERROR);
}

static void areas(void)
{
    POLYGON large = { 0x7FFFFFFF, some_points };
    POLYGON triangle;
    triangle.ulPoints = 3;
    triangle.aPointl = some_points;

    P(GpiEndArea, PMERR_NOT_IN_AREA, "no area is open", GpiEndArea(hps) == GPI_ERROR);
    P(GpiBeginArea, PMERR_INV_AREA_CONTROL, "an option PM does not define", !GpiBeginArea(hps, 0x1000));
    P(GpiPolygons, PMERR_INV_AREA_CONTROL, "an option PM does not define", GpiPolygons(hps, 1, &triangle, 0x1000, 0) == GPI_ERROR);
    P(GpiPolygons, PMERR_INV_LENGTH_OR_COUNT, "more than 4096 polygons, or more points than one shape holds", GpiPolygons(hps, 1, &large, POLYGON_NOBOUNDARY, 0) == GPI_ERROR);
    P(GpiPolygons, PMERR_INV_COORDINATE, "no memory at the polygons or their points", GpiPolygons(hps, 1, NOWHERE, POLYGON_NOBOUNDARY, 0) == GPI_ERROR);
    needs("an area", GpiBeginArea(hps, BA_NOBOUNDARY));
    P(GpiBeginArea, PMERR_ALREADY_IN_AREA, "an area is open", !GpiBeginArea(hps, BA_NOBOUNDARY));
    P(GpiPolygons, PMERR_ALREADY_IN_AREA, "an area is open", GpiPolygons(hps, 1, &triangle, POLYGON_NOBOUNDARY, 0) == GPI_ERROR);
    P(GpiBeginPath, PMERR_INV_IN_AREA, "an area is open", !GpiBeginPath(hps, 1));
    P(GpiSetPattern, PMERR_INV_IN_AREA, "an area is open", !GpiSetPattern(hps, PATSYM_SOLID));
    P(GpiSetAttrs, PMERR_INV_IN_AREA, "an area is open, and the attribute is none of lines, no colour and no mix", ({ AREABUNDLE solid = { 0 }; solid.usSymbol = PATSYM_SOLID; !GpiSetAttrs(hps, PRIM_AREA, ABB_SYMBOL, 0, &solid); }));
    P(GpiFloodFill, PMERR_INV_IN_AREA, "an area is open", GpiFloodFill(hps, FF_BOUNDARY, CLR_RED) == GPI_ERROR);
    P(GpiCharString, PMERR_INV_IN_AREA, "an area is open", GpiCharString(hps, 1, (PCCH)"a") == GPI_ERROR);
    no_brackets();
}

static void paths(void)
{
    LONG path = 1;
    P(GpiEndPath, PMERR_NOT_IN_PATH, "no path is open", !GpiEndPath(hps));
    P(GpiCloseFigure, PMERR_NOT_IN_PATH, "no path is open", !GpiCloseFigure(hps));
    P(GpiBeginPath, PMERR_INV_PATH_ID, "a path other than 1", !GpiBeginPath(hps, 2));
    P(GpiFillPath, PMERR_PATH_UNKNOWN, "no path is defined", GpiFillPath(hps, path, FPATH_ALTERNATE) == GPI_ERROR);
    P(GpiStrokePath, PMERR_PATH_UNKNOWN, "no path is defined", GpiStrokePath(hps, path, 0) == GPI_ERROR);
    P(GpiOutlinePath, PMERR_PATH_UNKNOWN, "no path is defined", GpiOutlinePath(hps, path, 0) == GPI_ERROR);
    P(GpiModifyPath, PMERR_PATH_UNKNOWN, "no path is defined", !GpiModifyPath(hps, path, MPATH_STROKE));
    P(GpiSetClipPath, PMERR_PATH_UNKNOWN, "no path is defined", !GpiSetClipPath(hps, path, SCP_AND));
    P(GpiPathToRegion, PMERR_PATH_UNKNOWN, "no path is defined", GpiPathToRegion(hps, path, FPATH_ALTERNATE) == RGN_ERROR);
    a_path();
    P(GpiFillPath, PMERR_INV_PATH_ID, "a path other than 1", GpiFillPath(hps, 2, FPATH_ALTERNATE) == GPI_ERROR);
    P(GpiFillPath, PMERR_INV_FILL_PATH_OPTIONS, "an option PM does not define", GpiFillPath(hps, path, 0x100) == GPI_ERROR);
    P(GpiStrokePath, PMERR_INV_PATH_ID, "a path other than 1", GpiStrokePath(hps, 2, 0) == GPI_ERROR);
    P(GpiStrokePath, PMERR_INV_RESERVED_FIELD, "options other than 0", GpiStrokePath(hps, path, 1) == GPI_ERROR);
    P(GpiOutlinePath, PMERR_INV_PATH_ID, "a path other than 1", GpiOutlinePath(hps, 2, 0) == GPI_ERROR);
    P(GpiOutlinePath, PMERR_INV_RESERVED_FIELD, "options other than 0", GpiOutlinePath(hps, path, 1) == GPI_ERROR);
    P(GpiModifyPath, PMERR_INV_PATH_ID, "a path other than 1", !GpiModifyPath(hps, 2, MPATH_STROKE));
    P(GpiModifyPath, PMERR_INV_MODIFY_PATH_MODE, "a mode PM does not define", !GpiModifyPath(hps, path, 9));
    P(GpiSetClipPath, PMERR_INV_PATH_ID, "a path other than 0 and 1", !GpiSetClipPath(hps, 2, SCP_AND));
    P(GpiSetClipPath, PMERR_INV_CLIP_PATH_OPTIONS, "an option PM does not define", !GpiSetClipPath(hps, path, 0x100));
    P(GpiPathToRegion, PMERR_INV_PATH_ID, "a path other than 1", GpiPathToRegion(hps, 2, FPATH_ALTERNATE) == RGN_ERROR);
    P(GpiPathToRegion, PMERR_INV_FILL_PATH_OPTIONS, "an option PM does not define", GpiPathToRegion(hps, path, 0x100) == RGN_ERROR);

    needs("a path begun", GpiBeginPath(hps, 1));
    P(GpiBeginPath, PMERR_ALREADY_IN_PATH, "a path is open", !GpiBeginPath(hps, 1));
    P(GpiBeginArea, PMERR_INV_IN_PATH, "a path is open", !GpiBeginArea(hps, BA_NOBOUNDARY));
    P(GpiPolygons, PMERR_INV_IN_PATH, "a path is open", ({ POLYGON none = { 0, some_points }; GpiPolygons(hps, 1, &none, POLYGON_NOBOUNDARY, 0) == GPI_ERROR; }));
    P(GpiFillPath, PMERR_INV_IN_PATH, "a path is open", GpiFillPath(hps, 1, FPATH_ALTERNATE) == GPI_ERROR);
    P(GpiFloodFill, PMERR_INV_IN_PATH, "a path is open", GpiFloodFill(hps, FF_BOUNDARY, CLR_RED) == GPI_ERROR);
    no_brackets();
}

void gpi_figures(void)
{
    lines();
    areas();
    paths();
}
