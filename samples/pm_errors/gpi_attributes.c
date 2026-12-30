/* SPDX-License-Identifier: GPL-3.0-or-later */
/* gpi_attributes.c - the errors of the calls that set and tell what the
 * primitives are drawn with. */
#include "gpi.h"

#define FIX(n) MAKEFIXED((n), 0)

static void one_each(void)
{
    SIZEF box = { 0, 0 };
    ARCPARAMS arc = { 0, 0, 0, 0 };
    (void)box;

    P(GpiSetColor, PMERR_INV_COLOR_ATTR, "a colour PM does not define", !GpiSetColor(hps, -100));
    P(GpiSetBackColor, PMERR_INV_BACKGROUND_COL_ATTR, "a colour PM does not define", !GpiSetBackColor(hps, -100));
    P(GpiSetMix, PMERR_INV_MIX_ATTR, "a mix PM does not define", !GpiSetMix(hps, 100));
    P(GpiSetBackMix, PMERR_INV_BACKGROUND_MIX_ATTR, "a mix PM does not define", !GpiSetBackMix(hps, 100));
    P(GpiSetLineType, PMERR_INV_LINE_TYPE_ATTR, "a type PM does not define", !GpiSetLineType(hps, 100));
    P(GpiSetLineWidth, PMERR_INV_LINE_WIDTH_ATTR, "a negative width", !GpiSetLineWidth(hps, FIX(-2)));
    P(GpiSetLineWidthGeom, PMERR_INV_GEOM_LINE_WIDTH_ATTR, "a negative width", !GpiSetLineWidthGeom(hps, -5));
    P(GpiSetLineEnd, PMERR_INV_LINE_END_ATTR, "an end PM does not define", !GpiSetLineEnd(hps, 100));
    P(GpiSetLineJoin, PMERR_INV_LINE_JOIN_ATTR, "a join PM does not define", !GpiSetLineJoin(hps, 100));
    P(GpiSetPattern, PMERR_INV_PATTERN_ATTR, "a pattern past 255", !GpiSetPattern(hps, 1000));
    P(GpiSetPatternSet, PMERR_INV_PATTERN_SET_ATTR, "an identifier that is none, or nobody's", !GpiSetPatternSet(hps, NO_LCID));
    P(GpiSetMarker, PMERR_INV_MARKER_SYMBOL_ATTR, "a symbol past 255", !GpiSetMarker(hps, 1000));
    P(GpiSetMarkerSet, PMERR_INV_MARKER_SET_ATTR, "an identifier that is none, or nobody's", !GpiSetMarkerSet(hps, NO_LCID));
    P(GpiSetCharSet, PMERR_INV_CHAR_SET_ATTR, "an identifier that is none, or nobody's", !GpiSetCharSet(hps, NO_LCID));
    P(GpiSetCharMode, PMERR_INV_CHAR_MODE_ATTR, "a mode PM does not define", !GpiSetCharMode(hps, 100));
    P(GpiSetCharDirection, PMERR_INV_CHAR_DIRECTION_ATTR, "a direction PM does not define", !GpiSetCharDirection(hps, 100));
    P(GpiSetTextAlignment, PMERR_INV_CHAR_ALIGN_ATTR, "an alignment PM does not define", !GpiSetTextAlignment(hps, 100, 100));
    P(GpiSetCharAngle, PMERR_INV_COORDINATE, "no memory at the angle", !GpiSetCharAngle(hps, NOWHERE));
    P(GpiSetCharShear, PMERR_INV_COORDINATE, "no memory at the shear", !GpiSetCharShear(hps, NOWHERE));
    P(GpiSetCharShear, PMERR_INV_CHAR_SHEAR_ATTR, "a shear along the base line: no height, but a width", ({ POINTL flat = { 1, 0 }; !GpiSetCharShear(hps, &flat); }));
    P(GpiSetCharBox, PMERR_INV_COORDINATE, "no memory at the box", !GpiSetCharBox(hps, NOWHERE));
    P(GpiSetMarkerBox, PMERR_INV_COORDINATE, "no memory at the box", !GpiSetMarkerBox(hps, NOWHERE));
    P(GpiSetPatternRefPoint, PMERR_INV_COORDINATE, "no memory at the point", !GpiSetPatternRefPoint(hps, NOWHERE));
    P(GpiSetArcParams, PMERR_INV_COORDINATE, "no memory at the parameters", !GpiSetArcParams(hps, NOWHERE));
    P(GpiSetDefArcParams, PMERR_INV_COORDINATE, "no memory at the parameters", !GpiSetDefArcParams(hps, NOWHERE));
    P(GpiSetAttrMode, PMERR_INV_ATTR_MODE, "a mode PM does not define", !GpiSetAttrMode(hps, 100));
    P(GpiPop, PMERR_INV_LENGTH_OR_COUNT, "a negative count", !GpiPop(hps, -1));
    P(GpiPop, PMERR_SEG_CALL_STACK_EMPTY, "fewer values were preserved than are to come back", !GpiPop(hps, 1));

    P(GpiQueryCharBox, PMERR_INVALID_PARAMETERS, "no memory for the box", !GpiQueryCharBox(hps, NOWHERE));
    P(GpiQueryCharAngle, PMERR_INVALID_PARAMETERS, "no memory for the angle", !GpiQueryCharAngle(hps, NOWHERE));
    P(GpiQueryCharShear, PMERR_INVALID_PARAMETERS, "no memory for the shear", !GpiQueryCharShear(hps, NOWHERE));
    P(GpiQueryMarkerBox, PMERR_INVALID_PARAMETERS, "no memory for the box", !GpiQueryMarkerBox(hps, NOWHERE));
    P(GpiQueryArcParams, PMERR_INVALID_PARAMETERS, "no memory for the parameters", !GpiQueryArcParams(hps, NOWHERE));
    P(GpiQueryDefArcParams, PMERR_INVALID_PARAMETERS, "no memory for the parameters", !GpiQueryDefArcParams(hps, NOWHERE));
    P(GpiQueryPatternRefPoint, PMERR_INVALID_PARAMETERS, "no memory for the point", !GpiQueryPatternRefPoint(hps, NOWHERE));
    P(GpiQueryCurrentPosition, PMERR_INVALID_PARAMETERS, "no memory for the position", !GpiQueryCurrentPosition(hps, NOWHERE));
    P(GpiSetCurrentPosition, PMERR_INV_COORDINATE, "no memory at the position", !GpiSetCurrentPosition(hps, NOWHERE));
    needs("the arc parameters as they were", GpiQueryArcParams(hps, &arc));
}

static LINEBUNDLE lines;
static CHARBUNDLE chars;
static MARKERBUNDLE marks;
static AREABUNDLE areas;

static BOOL set(LONG primitive, ULONG mask, PVOID bundle) { return GpiSetAttrs(hps, primitive, mask, 0, bundle); }
static BOOL set_default(LONG primitive, ULONG mask, PVOID bundle) { return GpiSetDefAttrs(hps, primitive, mask, bundle); }

/* The two calls that take a bundle refuse the same values. */
#define VALUE(error, when, primitive, mask, bundle) \
    P(GpiSetAttrs, PMERR_##error, when, !set(primitive, mask, &bundle)); \
    P(GpiSetDefAttrs, PMERR_##error, when, !set_default(primitive, mask, &bundle))

static void bundles(void)
{
    P(GpiSetAttrs, PMERR_INV_PRIMITIVE_TYPE, "a primitive PM does not define", !set(99, 0, &lines));
    P(GpiSetAttrs, PMERR_UNSUPPORTED_ATTR, "an attribute the primitive lacks", !set(PRIM_LINE, 0x80000000UL, &lines));
    P(GpiSetAttrs, PMERR_INV_COORDINATE, "no memory at the bundle", !set(PRIM_LINE, LBB_COLOR, NOWHERE));
    P(GpiSetDefAttrs, PMERR_INV_PRIMITIVE_TYPE, "a primitive PM does not define", !set_default(99, 0, &lines));
    P(GpiSetDefAttrs, PMERR_UNSUPPORTED_ATTR, "an attribute the primitive lacks", !set_default(PRIM_LINE, 0x80000000UL, &lines));
    P(GpiSetDefAttrs, PMERR_INV_COORDINATE, "no memory at the bundle", !set_default(PRIM_LINE, LBB_COLOR, NOWHERE));
    P(GpiQueryAttrs, PMERR_INV_PRIMITIVE_TYPE, "a primitive PM does not define", GpiQueryAttrs(hps, 99, 0, &lines) == GPI_ALTERROR);
    P(GpiQueryAttrs, PMERR_UNSUPPORTED_ATTR, "an attribute the primitive lacks", GpiQueryAttrs(hps, PRIM_LINE, 0x80000000UL, &lines) == GPI_ALTERROR);
    P(GpiQueryAttrs, PMERR_INVALID_PARAMETERS, "no memory for the bundle", GpiQueryAttrs(hps, PRIM_LINE, LBB_COLOR, NOWHERE) == GPI_ALTERROR);
    P(GpiQueryDefAttrs, PMERR_INV_PRIMITIVE_TYPE, "a primitive PM does not define", !GpiQueryDefAttrs(hps, 99, 0, &lines));
    P(GpiQueryDefAttrs, PMERR_UNSUPPORTED_ATTR, "an attribute the primitive lacks", !GpiQueryDefAttrs(hps, PRIM_LINE, 0x80000000UL, &lines));
    P(GpiQueryDefAttrs, PMERR_INVALID_PARAMETERS, "no memory for the bundle", !GpiQueryDefAttrs(hps, PRIM_LINE, LBB_COLOR, NOWHERE));

    lines.lColor = lines.lBackColor = -100;
    lines.usMixMode = lines.usBackMixMode = 100;
    lines.fxWidth = FIX(-2);
    lines.lGeomWidth = -5;
    lines.usType = lines.usEnd = lines.usJoin = 100;
    VALUE(INV_COLOR_ATTR, "a colour PM does not define", PRIM_LINE, LBB_COLOR, lines);
    VALUE(INV_BACKGROUND_COL_ATTR, "a colour PM does not define", PRIM_LINE, LBB_BACK_COLOR, lines);
    VALUE(INV_MIX_ATTR, "a mix PM does not define", PRIM_LINE, LBB_MIX_MODE, lines);
    VALUE(INV_BACKGROUND_MIX_ATTR, "a mix PM does not define", PRIM_LINE, LBB_BACK_MIX_MODE, lines);
    VALUE(INV_LINE_WIDTH_ATTR, "a negative width", PRIM_LINE, LBB_WIDTH, lines);
    VALUE(INV_GEOM_LINE_WIDTH_ATTR, "a negative width", PRIM_LINE, LBB_GEOM_WIDTH, lines);
    VALUE(INV_LINE_TYPE_ATTR, "a type PM does not define", PRIM_LINE, LBB_TYPE, lines);
    VALUE(INV_LINE_END_ATTR, "an end PM does not define", PRIM_LINE, LBB_END, lines);
    VALUE(INV_LINE_JOIN_ATTR, "a join PM does not define", PRIM_LINE, LBB_JOIN, lines);
    chars.usSet = NO_LCID;
    chars.usPrecision = chars.usDirection = 100;
    chars.usTextAlign = 0xFFFF;
    chars.ptlShear.x = 1;
    VALUE(INV_CHAR_SET_ATTR, "an identifier that is none, or nobody's", PRIM_CHAR, CBB_SET, chars);
    VALUE(INV_CHAR_MODE_ATTR, "a mode PM does not define", PRIM_CHAR, CBB_MODE, chars);
    VALUE(INV_CHAR_DIRECTION_ATTR, "a direction PM does not define", PRIM_CHAR, CBB_DIRECTION, chars);
    VALUE(INV_CHAR_ANGLE_ATTR, "0, 0, which only `GpiSetCharAngle` takes as the default", PRIM_CHAR, CBB_ANGLE, chars);
    VALUE(INV_CHAR_SHEAR_ATTR, "a shear along the base line: no height, but a width", PRIM_CHAR, CBB_SHEAR, chars);
    VALUE(INV_CHAR_ALIGN_ATTR, "an alignment PM does not define", PRIM_CHAR, CBB_TEXT_ALIGN, chars);
    marks.usSet = NO_LCID;
    marks.usSymbol = 1000;
    VALUE(INV_MARKER_SET_ATTR, "an identifier that is none, or nobody's", PRIM_MARKER, MBB_SET, marks);
    VALUE(INV_MARKER_SYMBOL_ATTR, "a symbol past 255", PRIM_MARKER, MBB_SYMBOL, marks);
    areas.usSet = NO_LCID;
    areas.usSymbol = 1000;
    VALUE(INV_PATTERN_SET_ATTR, "an identifier that is none, or nobody's", PRIM_AREA, ABB_SET, areas);
    VALUE(INV_PATTERN_ATTR, "a pattern past 255", PRIM_AREA, ABB_SYMBOL, areas);
}

void gpi_attributes(void)
{
    one_each();
    bundles();
}
