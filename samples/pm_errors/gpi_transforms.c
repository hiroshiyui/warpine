/* SPDX-License-Identifier: GPL-3.0-or-later */
/* gpi_transforms.c - the errors of the calls on coordinates. */
#include "gpi.h"

#define ONE MAKEFIXED(1, 0)

static MATRIXLF unity = { ONE, 0, 0, 0, ONE, 0, 0, 0, 1 }, skewed = { ONE, 0, 5, 0, ONE, 0, 0, 0, 1 },
                huge = { MAKEFIXED(30000, 0), 0, 0, 0, ONE, 0, 0, 0, 1 };

static void matrices(void)
{
    MATRIXLF m;
    FIXED scale[2] = { ONE, ONE }, wide[2] = { MAKEFIXED(30000, 0), ONE };
    POINTL away = { 100000000, 0 };
#define MATRIX(set, query) \
    P(set, PMERR_INV_LENGTH_OR_COUNT, "more than 9 elements, or a negative number", !set(hps, 10, &unity, TRANSFORM_REPLACE)); \
    P(set, PMERR_INV_MATRIX_ELEMENT, "a third column other than 0, 0, 1, or no memory at the elements", !set(hps, 9, &skewed, TRANSFORM_REPLACE) && !set(hps, 9, NOWHERE, TRANSFORM_REPLACE)); \
    P(set, PMERR_INV_TRANSFORM_TYPE, "a way to combine them PM does not define", !set(hps, 9, &unity, 99)); \
    P(query, PMERR_INV_LENGTH_OR_COUNT, "more than 9 elements, or a negative number", !query(hps, 10, &m)); \
    P(query, PMERR_INV_MATRIX_ELEMENT, "no memory for the elements", !query(hps, 9, NOWHERE))
    MATRIX(GpiSetModelTransformMatrix, GpiQueryModelTransformMatrix);
    MATRIX(GpiSetDefaultViewMatrix, GpiQueryDefaultViewMatrix);
    MATRIX(GpiSetViewingTransformMatrix, GpiQueryViewingTransformMatrix);

#define HUGE_ONE(set) \
    P(set, PMERR_COORDINATE_OVERFLOW, "the combined transform has numbers past those there are", set(hps, 9, &huge, TRANSFORM_REPLACE) && !set(hps, 9, &huge, TRANSFORM_ADD)); \
    needs("the transform back", set(hps, 9, &unity, TRANSFORM_REPLACE))
    HUGE_ONE(GpiSetModelTransformMatrix);
    HUGE_ONE(GpiSetDefaultViewMatrix);

    P(GpiTranslate, PMERR_INV_TRANSFORM_TYPE, "a way to combine them PM does not define", !GpiTranslate(hps, &m, 99, &origin));
    P(GpiScale, PMERR_INV_TRANSFORM_TYPE, "a way to combine them PM does not define", !GpiScale(hps, &m, 99, scale, &origin));
    P(GpiRotate, PMERR_INV_TRANSFORM_TYPE, "a way to combine them PM does not define", !GpiRotate(hps, &m, 99, ONE, &origin));
    P(GpiTranslate, PMERR_INV_COORDINATE, "no memory at the distance", !GpiTranslate(hps, &m, TRANSFORM_REPLACE, NOWHERE));
    P(GpiScale, PMERR_INV_COORDINATE, "no memory at the factors or the centre", !GpiScale(hps, &m, TRANSFORM_REPLACE, scale, NOWHERE));
    P(GpiRotate, PMERR_INV_COORDINATE, "no memory at the centre", !GpiRotate(hps, &m, TRANSFORM_REPLACE, ONE, NOWHERE));
    m = skewed;
    P(GpiTranslate, PMERR_INV_MATRIX_ELEMENT, "a third column other than 0, 0, 1, or no memory at the elements", !GpiTranslate(hps, &m, TRANSFORM_ADD, &origin) && !GpiTranslate(hps, NOWHERE, TRANSFORM_ADD, &origin));
    P(GpiScale, PMERR_INV_MATRIX_ELEMENT, "a third column other than 0, 0, 1, or no memory at the elements", !GpiScale(hps, &m, TRANSFORM_ADD, scale, &origin) && !GpiScale(hps, NOWHERE, TRANSFORM_ADD, scale, &origin));
    P(GpiRotate, PMERR_INV_MATRIX_ELEMENT, "a third column other than 0, 0, 1, or no memory at the elements", !GpiRotate(hps, &m, TRANSFORM_ADD, ONE, &origin) && !GpiRotate(hps, NOWHERE, TRANSFORM_ADD, ONE, &origin));
    m = huge;
    P(GpiScale, PMERR_COORDINATE_OVERFLOW, "the combined transform has numbers past those there are", !GpiScale(hps, &m, TRANSFORM_ADD, wide, &origin));
    m.lM31 = 100000000;
    P(GpiTranslate, PMERR_COORDINATE_OVERFLOW, "the combined transform has numbers past those there are", !GpiTranslate(hps, &m, TRANSFORM_ADD, &away));
    P(GpiRotate, PMERR_COORDINATE_OVERFLOW, "the combined transform has numbers past those there are", ({ away.x = 0; away.y = 100000000; !GpiRotate(hps, &m, TRANSFORM_ADD, MAKEFIXED(90, 0), &away); }));
}

static void spaces_between(void)
{
    MATRIXLF large = { 0x7FFFFFFF, 0, 0, 0, 0x7FFFFFFF, 0, 0, 0, 1 }, tilted = { ONE, 0, 1, 0, ONE, 0, 0, 0, 1 };
    POINTL pt = { 1, 1 }, huge = { 0x7FFFFFFF, 0x7FFFFFFF };
    RECTL turned = { 9, 9, 0, 0 }, wide = { 0, 0, 0x20000000, 9 }, out;
    HPS window;

    P(GpiConvert, PMERR_INV_COORD_SPACE, "a space PM does not define", !GpiConvert(hps, 99, CVTC_DEVICE, 1, &pt));
    P(GpiConvert, PMERR_INV_LENGTH_OR_COUNT, "a negative count", !GpiConvert(hps, CVTC_WORLD, CVTC_DEVICE, -1, &pt));
    P(GpiConvert, PMERR_INV_COORDINATE, "no memory at the points", !GpiConvert(hps, CVTC_WORLD, CVTC_DEVICE, 1, NOWHERE));
    P(GpiConvertWithMatrix, PMERR_INV_LENGTH_OR_COUNT, "a negative number of points, or more than 9 elements", !GpiConvertWithMatrix(hps, -1, &pt, 9, &unity));
    P(GpiConvertWithMatrix, PMERR_INV_COORDINATE, "no memory at the points", !GpiConvertWithMatrix(hps, 1, NOWHERE, 9, &unity));
    P(GpiConvertWithMatrix, PMERR_INV_MATRIX_ELEMENT, "a third column other than 0, 0, 1, or no memory at the elements", !GpiConvertWithMatrix(hps, 1, &pt, 9, &tilted) && !GpiConvertWithMatrix(hps, 1, &pt, 9, NOWHERE));
    P(GpiConvertWithMatrix, PMERR_COORDINATE_OVERFLOW, "a point that lies past 32 bits then", !GpiConvertWithMatrix(hps, 1, &huge, 9, &large));
    needs("a large scale", GpiSetModelTransformMatrix(hps, 9, &large, TRANSFORM_REPLACE));
    P(GpiConvert, PMERR_COORDINATE_OVERFLOW, "a point that lies past 32 bits then", !GpiConvert(hps, CVTC_WORLD, CVTC_DEVICE, 1, &huge));
    GpiSetModelTransformMatrix(hps, 9, &unity, TRANSFORM_REPLACE);

    P(GpiSetPageViewport, PMERR_INV_COORDINATE, "no memory at the rectangle", !GpiSetPageViewport(hps, NOWHERE));
    P(GpiSetPageViewport, PMERR_INV_PAGE_VIEWPORT, "a rectangle the wrong way round", !GpiSetPageViewport(hps, &turned));
    P(GpiSetGraphicsField, PMERR_INV_COORDINATE, "a rectangle past 28 bits, or no memory at it", !GpiSetGraphicsField(hps, &wide));
    P(GpiSetGraphicsField, PMERR_INV_GRAPHICS_FIELD, "a rectangle the wrong way round", !GpiSetGraphicsField(hps, &turned));
    P(GpiSetViewingLimits, PMERR_INV_COORDINATE, "no memory at the rectangle", !GpiSetViewingLimits(hps, NOWHERE));
    P(GpiSetDefViewingLimits, PMERR_INV_VIEWING_LIMITS, "the wrong way round, or past 28 bits", ({ RECTL turned = { 10, 10, 0, 0 }; !GpiSetDefViewingLimits(hps, &turned); }));
    P(GpiSetDefViewingLimits, PMERR_INV_COORDINATE, "no memory at the rectangle", !GpiSetDefViewingLimits(hps, NOWHERE));
    P(GpiQueryPageViewport, PMERR_INV_COORDINATE, "no memory for the rectangle", !GpiQueryPageViewport(hps, NOWHERE));
    P(GpiQueryGraphicsField, PMERR_INV_COORDINATE, "no memory for the rectangle", !GpiQueryGraphicsField(hps, NOWHERE));
    P(GpiQueryViewingLimits, PMERR_INV_COORDINATE, "no memory for the rectangle", !GpiQueryViewingLimits(hps, NOWHERE));
    P(GpiQueryDefViewingLimits, PMERR_INV_COORDINATE, "no memory for the rectangle", !GpiQueryDefViewingLimits(hps, NOWHERE));
    P(GpiQueryPS, PMERR_INVALID_PARAMETERS, "no memory for the size", !GpiQueryPS(hps, NO_MEMORY));

    GpiSetDrawingMode(hps, DM_RETAIN);
    needs("a segment", GpiOpenSegment(hps, 1));
    P(GpiSetViewingTransformMatrix, PMERR_INV_IN_SEG, "a segment is open", !GpiSetViewingTransformMatrix(hps, 9, &unity, TRANSFORM_REPLACE));
    GpiCloseSegment(hps);
    window = WinGetPS(client);
    needs("the rest", window != NULLHANDLE && WinReleasePS(window) && GpiQueryViewingLimits(hps, &out) && GpiResetPS(hps, GRES_ALL));
}

void gpi_transforms(void)
{
    matrices();
    spaces_between();
}
