/* SPDX-License-Identifier: GPL-3.0-or-later */
/* gpi_segments.c - the errors of the calls on segments, and of the ones that
 * draw them. */
#include "gpi.h"

#define ONE MAKEFIXED(1, 0)

static MATRIXLF unity = { ONE, 0, 0, 0, ONE, 0, 0, 0, 1 }, skewed = { ONE, 0, 5, 0, ONE, 0, 0, 0, 1 },
                huge = { MAKEFIXED(30000, 0), 0, 0, 0, ONE, 0, 0, 0, 1 };
static LONG found[4];

/* A segment that draws one line. */
static void a_segment(LONG name, LONG chained)
{
    GpiSetInitialSegmentAttrs(hps, ATTR_CHAINED, chained);
    needs("a segment opened", GpiOpenSegment(hps, name));
    GpiMove(hps, &origin);
    GpiLine(hps, &some_points[2]);
    needs("... and closed", GpiCloseSegment(hps));
}

static void opening(void)
{
    P(GpiCloseSegment, PMERR_NOT_IN_SEG, "no segment is open", !GpiCloseSegment(hps));
    P(GpiSetDrawingMode, PMERR_INV_DRAWING_MODE, "a mode PM does not define", !GpiSetDrawingMode(hps, 9));
    P(GpiOpenSegment, PMERR_INV_SEG_NAME, "a negative number", !GpiOpenSegment(hps, -1));
    P(GpiSetInitialSegmentAttrs, PMERR_INV_SEG_ATTR, "an attribute PM does not define", !GpiSetInitialSegmentAttrs(hps, 99, ATTR_ON));
    P(GpiSetInitialSegmentAttrs, PMERR_INV_SEG_ATTR_VALUE, "neither `ATTR_ON` nor `ATTR_OFF`", !GpiSetInitialSegmentAttrs(hps, ATTR_VISIBLE, 9));
    P(GpiQueryInitialSegmentAttrs, PMERR_INV_SEG_ATTR, "an attribute PM does not define", GpiQueryInitialSegmentAttrs(hps, 99) == ATTR_ERROR);
    needs("dynamic segments", GpiSetDrawingMode(hps, DM_RETAIN) && GpiSetInitialSegmentAttrs(hps, ATTR_DYNAMIC, ATTR_ON));
    P(GpiOpenSegment, PMERR_DYNAMIC_SEG_ZERO_INV, "a dynamic segment without a number", !GpiOpenSegment(hps, 0));
    GpiSetDrawingMode(hps, DM_DRAWANDRETAIN);
    P(GpiOpenSegment, PMERR_INV_MODE_FOR_OPEN_DYN, "a dynamic segment while the mode is not `DM_RETAIN`", !GpiOpenSegment(hps, 7));
    GpiSetInitialSegmentAttrs(hps, ATTR_DYNAMIC, ATTR_OFF);
    GpiSetInitialSegmentAttrs(hps, ATTR_CHAINED, ATTR_OFF);
    P(GpiOpenSegment, PMERR_UNCHAINED_SEG_ZERO_INV, "a segment outside the chain without a number", !GpiOpenSegment(hps, 0));
    GpiSetDrawingMode(hps, DM_RETAIN);
    a_segment(1, ATTR_ON);
    GpiSetDrawingMode(hps, DM_DRAWANDRETAIN);
    P(GpiOpenSegment, PMERR_INV_MODE_FOR_REOPEN_SEG, "the segment is there, and the mode is not `DM_RETAIN`", !GpiOpenSegment(hps, 1));
    GpiSetDrawingMode(hps, DM_RETAIN);

    GpiBeginArea(hps, BA_NOBOUNDARY);
    P(GpiOpenSegment, PMERR_AREA_INCOMPLETE, "a warning: an open area was given up", GpiOpenSegment(hps, 2));
    P(GpiOpenSegment, PMERR_ALREADY_IN_SEG, "a segment is open", !GpiOpenSegment(hps, 3));
    P(GpiSetDrawingMode, PMERR_INV_IN_SEG, "a segment is open", !GpiSetDrawingMode(hps, DM_DRAW));
    P(GpiSetDrawControl, PMERR_INV_IN_SEG, "a segment is open", !GpiSetDrawControl(hps, DCTL_DISPLAY, DCTL_ON));
    GpiBeginArea(hps, BA_NOBOUNDARY);
    P(GpiCloseSegment, PMERR_AREA_INCOMPLETE, "a warning: an open area was given up", GpiCloseSegment(hps));
    GpiBeginPath(hps, 1);
    P(GpiOpenSegment, PMERR_PATH_INCOMPLETE, "a warning: an open path was given up", GpiOpenSegment(hps, 3));
    GpiBeginPath(hps, 1);
    P(GpiCloseSegment, PMERR_PATH_INCOMPLETE, "a warning: an open path was given up", GpiCloseSegment(hps));
    needs("those segments gone", GpiDeleteSegments(hps, 1, 10));
}

static void about_segments(void)
{
    GpiSetDrawingMode(hps, DM_RETAIN);
    a_segment(1, ATTR_ON);
    a_segment(2, ATTR_ON);
    a_segment(3, ATTR_OFF);

    P(GpiDeleteSegment, PMERR_INV_SEG_NAME, "0, or a negative number, or no such segment", !GpiDeleteSegment(hps, -1));
    P(GpiDeleteSegments, PMERR_INV_SEG_NAME, "0, or a negative number", !GpiDeleteSegments(hps, -1, 5));
    GpiOpenSegment(hps, 9);
    GpiBeginArea(hps, BA_NOBOUNDARY);
    P(GpiDeleteSegment, PMERR_AREA_INCOMPLETE, "a warning: the open segment had an open area", GpiDeleteSegment(hps, 9));
    GpiOpenSegment(hps, 9);
    GpiBeginPath(hps, 1);
    P(GpiDeleteSegment, PMERR_PATH_INCOMPLETE, "a warning: the open segment had an open path", GpiDeleteSegment(hps, 9));
    GpiOpenSegment(hps, 9);
    GpiBeginArea(hps, BA_NOBOUNDARY);
    P(GpiDeleteSegments, PMERR_AREA_INCOMPLETE, "a warning: the open segment had an open area", GpiDeleteSegments(hps, 9, 9));
    GpiOpenSegment(hps, 9);
    GpiBeginPath(hps, 1);
    P(GpiDeleteSegments, PMERR_PATH_INCOMPLETE, "a warning: the open segment had an open path", GpiDeleteSegments(hps, 9, 9));
    P(GpiQuerySegmentNames, PMERR_INV_SEG_NAME, "0, or a negative number", GpiQuerySegmentNames(hps, -1, 5, 4, found) == GPI_ALTERROR);
    P(GpiQuerySegmentNames, PMERR_INV_LENGTH_OR_COUNT, "a negative count", GpiQuerySegmentNames(hps, 1, 5, -1, found) == GPI_ALTERROR);
    P(GpiSetSegmentAttrs, PMERR_INV_SEG_NAME, "0, or a negative number", !GpiSetSegmentAttrs(hps, -1, ATTR_VISIBLE, ATTR_ON));
    P(GpiSetSegmentAttrs, PMERR_INV_SEG_ATTR, "an attribute PM does not define", !GpiSetSegmentAttrs(hps, 1, 99, ATTR_ON));
    P(GpiSetSegmentAttrs, PMERR_INV_SEG_ATTR_VALUE, "neither `ATTR_ON` nor `ATTR_OFF`", !GpiSetSegmentAttrs(hps, 1, ATTR_VISIBLE, 9));
    P(GpiSetSegmentAttrs, PMERR_SEG_NOT_FOUND, "no such segment", !GpiSetSegmentAttrs(hps, 9, ATTR_VISIBLE, ATTR_ON));
    P(GpiQuerySegmentAttrs, PMERR_INV_SEG_NAME, "0, or a negative number", GpiQuerySegmentAttrs(hps, -1, ATTR_VISIBLE) == ATTR_ERROR);
    P(GpiQuerySegmentAttrs, PMERR_INV_SEG_ATTR, "an attribute PM does not define", GpiQuerySegmentAttrs(hps, 1, 99) == ATTR_ERROR);
    P(GpiQuerySegmentAttrs, PMERR_SEG_NOT_FOUND, "no such segment", GpiQuerySegmentAttrs(hps, 9, ATTR_VISIBLE) == ATTR_ERROR);
    P(GpiSetSegmentPriority, PMERR_INV_SEG_NAME, "0, or a negative number", !GpiSetSegmentPriority(hps, -1, 1, LOWER_PRI));
    P(GpiSetSegmentPriority, PMERR_INV_ORDERING_PARM, "neither `LOWER_PRI` nor `HIGHER_PRI`", !GpiSetSegmentPriority(hps, 1, 2, 9));
    P(GpiSetSegmentPriority, PMERR_SEG_AND_REFSEG_ARE_SAME, "one segment, twice", !GpiSetSegmentPriority(hps, 1, 1, LOWER_PRI));
    P(GpiSetSegmentPriority, PMERR_SEG_NOT_FOUND, "no such segment, or the other one is not in the chain", !GpiSetSegmentPriority(hps, 9, 1, LOWER_PRI));
    P(GpiQuerySegmentPriority, PMERR_INV_SEG_NAME, "a negative number", GpiQuerySegmentPriority(hps, -1, LOWER_PRI) == GPI_ALTERROR);
    P(GpiQuerySegmentPriority, PMERR_INV_ORDERING_PARM, "neither `LOWER_PRI` nor `HIGHER_PRI`", GpiQuerySegmentPriority(hps, 1, 9) == GPI_ALTERROR);
    P(GpiQuerySegmentPriority, PMERR_SEG_NOT_FOUND, "no such segment", GpiQuerySegmentPriority(hps, 9, LOWER_PRI) == GPI_ALTERROR);
    P(GpiQuerySegmentPriority, PMERR_SEG_NOT_CHAINED, "the segment is not in the chain", GpiQuerySegmentPriority(hps, 3, LOWER_PRI) == GPI_ALTERROR);
    P(GpiSetSegmentTransformMatrix, PMERR_INV_SEG_NAME, "0, or a negative number", !GpiSetSegmentTransformMatrix(hps, -1, 9, &unity, TRANSFORM_REPLACE));
    P(GpiSetSegmentTransformMatrix, PMERR_INV_LENGTH_OR_COUNT, "more than 9 elements, or a negative number", !GpiSetSegmentTransformMatrix(hps, 1, 10, &unity, TRANSFORM_REPLACE));
    P(GpiSetSegmentTransformMatrix, PMERR_INV_MATRIX_ELEMENT, "a third column other than 0, 0, 1", !GpiSetSegmentTransformMatrix(hps, 1, 9, &skewed, TRANSFORM_REPLACE));
    P(GpiSetSegmentTransformMatrix, PMERR_INV_TRANSFORM_TYPE, "a way to combine them PM does not define", !GpiSetSegmentTransformMatrix(hps, 1, 9, &unity, 99));
    P(GpiSetSegmentTransformMatrix, PMERR_COORDINATE_OVERFLOW, "the combined transform has numbers past those there are", GpiSetSegmentTransformMatrix(hps, 1, 9, &huge, TRANSFORM_REPLACE) && !GpiSetSegmentTransformMatrix(hps, 1, 9, &huge, TRANSFORM_ADD));
    needs("the transform back", GpiSetSegmentTransformMatrix(hps, 1, 9, &unity, TRANSFORM_REPLACE));
    P(GpiSetSegmentTransformMatrix, PMERR_INV_IN_SEG, "the segment is the open one", GpiOpenSegment(hps, 1) && !GpiSetSegmentTransformMatrix(hps, 1, 9, &unity, TRANSFORM_REPLACE));
    GpiCloseSegment(hps);
    P(GpiSetSegmentTransformMatrix, PMERR_SEG_NOT_FOUND, "no such segment", !GpiSetSegmentTransformMatrix(hps, 9, 9, &unity, TRANSFORM_REPLACE));
    P(GpiQuerySegmentTransformMatrix, PMERR_INV_SEG_NAME, "0, or a negative number", !GpiQuerySegmentTransformMatrix(hps, -1, 9, &unity));
    P(GpiQuerySegmentTransformMatrix, PMERR_INV_LENGTH_OR_COUNT, "more than 9 elements, or a negative number", !GpiQuerySegmentTransformMatrix(hps, 1, 10, &unity));
    P(GpiQuerySegmentTransformMatrix, PMERR_SEG_NOT_FOUND, "no such segment", !GpiQuerySegmentTransformMatrix(hps, 9, 9, &unity));
}

static void drawing_them(void)
{
    LONG stop = 0;
    HMF hmf = a_metafile();
    GpiSetDrawingMode(hps, DM_DRAW);
    P(GpiDrawSegment, PMERR_INV_SEG_NAME, "0, or a negative number", !GpiDrawSegment(hps, -1));
    P(GpiDrawSegment, PMERR_SEG_NOT_FOUND, "no such segment", !GpiDrawSegment(hps, 9));
    P(GpiDrawFrom, PMERR_INV_SEG_NAME, "0, or a negative number", !GpiDrawFrom(hps, -1, 2));
    P(GpiDrawFrom, PMERR_SEG_NOT_FOUND, "no such segment to start with", !GpiDrawFrom(hps, 9, 2));
    P(GpiDrawFrom, PMERR_SEG_NOT_CHAINED, "the first one is not in the chain", !GpiDrawFrom(hps, 3, 2));
    P(GpiRemoveDynamics, PMERR_INV_SEG_NAME, "0, or a negative number", !GpiRemoveDynamics(hps, -1, 2));
    P(GpiSetDrawControl, PMERR_INV_DRAW_CONTROL, "a control PM does not define", !GpiSetDrawControl(hps, 99, DCTL_ON));
    P(GpiSetDrawControl, PMERR_INV_DRAW_VALUE, "neither `DCTL_ON` nor `DCTL_OFF`", !GpiSetDrawControl(hps, DCTL_DISPLAY, 9));
    P(GpiSetDrawControl, PMERR_INV_MICROPS_DRAW_CONTROL, "erasing or dynamic segments, for a micro space", !GpiSetDrawControl(micro, DCTL_ERASE, DCTL_ON));
    P(GpiQueryDrawControl, PMERR_INV_DRAW_CONTROL, "a control PM does not define", GpiQueryDrawControl(hps, 99) == DCTL_ERROR);
    P(GpiQueryDrawControl, PMERR_INV_MICROPS_DRAW_CONTROL, "erasing or dynamic segments, for a micro space", GpiQueryDrawControl(micro, DCTL_ERASE) == DCTL_ERROR);
    P(GpiQueryBoundaryData, PMERR_INVALID_PARAMETERS, "no memory for them", !GpiQueryBoundaryData(hps, NOWHERE));
    P(GpiSetStopDraw, PMERR_INV_STOP_DRAW_VALUE, "neither `SDW_ON` nor `SDW_OFF`", !GpiSetStopDraw(hps, 9));
    GpiSetStopDraw(hps, SDW_ON);
    P(GpiDrawChain, PMERR_STOP_DRAW_OCCURRED, "a warning: `GpiSetStopDraw` ended the drawing", GpiDrawChain(hps));
    P(GpiDrawSegment, PMERR_STOP_DRAW_OCCURRED, "a warning: `GpiSetStopDraw` ended the drawing", GpiDrawSegment(hps, 1));
    P(GpiDrawFrom, PMERR_STOP_DRAW_OCCURRED, "a warning: `GpiSetStopDraw` ended the drawing", GpiDrawFrom(hps, 1, 2));
    P(GpiCallSegmentMatrix, PMERR_STOP_DRAW_OCCURRED, "a warning: `GpiSetStopDraw` ended the drawing", GpiCallSegmentMatrix(hps, 3, 9, &unity, TRANSFORM_REPLACE) != GPI_ERROR);
    needs("a metafile", hmf != NULLHANDLE);
    P(GpiPlayMetaFile, PMERR_STOP_DRAW_OCCURRED, "a warning: `GpiSetStopDraw` ended the drawing", GpiPlayMetaFile(hps, hmf, 0, NULL, NULL, 0, NULL) != GPI_ERROR);
    GpiDeleteMetaFile(hmf);
    GpiSetStopDraw(hps, SDW_OFF);
    needs("drawing goes on", stop == 0);
    P(GpiDrawChain, PMERR_INV_MICROPS_FUNCTION, "a micro space", !GpiDrawChain(micro));

    P(GpiCallSegmentMatrix, PMERR_INV_SEG_NAME, "0, or a negative number", GpiCallSegmentMatrix(hps, -1, 9, &unity, TRANSFORM_REPLACE) == GPI_ERROR);
    P(GpiCallSegmentMatrix, PMERR_INV_LENGTH_OR_COUNT, "more than 9 elements, or a negative number", GpiCallSegmentMatrix(hps, 3, 10, &unity, TRANSFORM_REPLACE) == GPI_ERROR);
    P(GpiCallSegmentMatrix, PMERR_INV_MATRIX_ELEMENT, "a third column other than 0, 0, 1", GpiCallSegmentMatrix(hps, 3, 9, &skewed, TRANSFORM_REPLACE) == GPI_ERROR);
    P(GpiCallSegmentMatrix, PMERR_INV_TRANSFORM_TYPE, "a way to combine them PM does not define", GpiCallSegmentMatrix(hps, 3, 9, &unity, 99) == GPI_ERROR);
    P(GpiCallSegmentMatrix, PMERR_CALLED_SEG_NOT_FOUND, "no such segment", GpiCallSegmentMatrix(hps, 9, 9, &unity, TRANSFORM_REPLACE) == GPI_ERROR);
    P(GpiCallSegmentMatrix, PMERR_CALLED_SEG_IS_CHAINED, "the segment is in the chain", GpiCallSegmentMatrix(hps, 1, 9, &unity, TRANSFORM_REPLACE) == GPI_ERROR);
    GpiSetDrawingMode(hps, DM_RETAIN);
    GpiSetInitialSegmentAttrs(hps, ATTR_CHAINED, ATTR_OFF);
    needs("a segment to call itself", GpiOpenSegment(hps, 4));
    P(GpiCallSegmentMatrix, PMERR_CALLED_SEG_IS_CURRENT, "the segment is the open one", GpiCallSegmentMatrix(hps, 4, 9, &unity, TRANSFORM_REPLACE) == GPI_ERROR);
    P(GpiQueryColor, PMERR_INV_IN_RETAIN_MODE, "the open segment only keeps what is put into it", GpiQueryColor(hps) == CLR_ERROR);
    GpiCloseSegment(hps);
}

/* Two segments that call one another. */
static void calling_in_a_ring(void)
{
    GpiOpenSegment(hps, 5);
    needs("a call of the fourth", GpiCallSegmentMatrix(hps, 4, 9, &unity, TRANSFORM_REPLACE) != GPI_ERROR);
    GpiCloseSegment(hps);
    GpiOpenSegment(hps, 4);
    needs("... which calls back", GpiCallSegmentMatrix(hps, 5, 9, &unity, TRANSFORM_REPLACE) != GPI_ERROR);
    GpiCloseSegment(hps);
    GpiSetDrawingMode(hps, DM_DRAW);
    P(GpiDrawSegment, PMERR_SEG_CALL_RECURSIVE, "a segment it draws calls itself, also by way of others", !GpiDrawSegment(hps, 4));
    P(GpiCallSegmentMatrix, PMERR_SEG_CALL_RECURSIVE, "the segment calls itself, also by way of others", GpiCallSegmentMatrix(hps, 4, 9, &unity, TRANSFORM_REPLACE) == GPI_ERROR);
    GpiSetDrawingMode(hps, DM_RETAIN);
    needs("a segment that brings back what was never preserved", GpiOpenSegment(hps, 6) && GpiPop(hps, 1) && GpiCloseSegment(hps) && GpiSetDrawingMode(hps, DM_DRAW));
    P(GpiCallSegmentMatrix, PMERR_SEG_CALL_STACK_EMPTY, "the called segment brings back more values than it preserved", GpiCallSegmentMatrix(hps, 6, 9, &unity, TRANSFORM_REPLACE) == GPI_ERROR);
    needs("a huge transform", GpiSetModelTransformMatrix(hps, 9, &huge, TRANSFORM_REPLACE));
    P(GpiCallSegmentMatrix, PMERR_COORDINATE_OVERFLOW, "the combined transform has numbers past those there are", GpiCallSegmentMatrix(hps, 6, 9, &huge, TRANSFORM_ADD) == GPI_ERROR);
}

void gpi_segments(void)
{
    opening();
    about_segments();
    drawing_them();
    calling_in_a_ring();
    needs("no segment left", GpiResetPS(hps, GRES_ALL) && GpiQuerySegmentNames(hps, 1, 10, 4, found) == 0);
}
