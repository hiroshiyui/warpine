/* SPDX-License-Identifier: GPL-3.0-or-later */
/* gpi_text.c - the errors of the calls that draw and measure text, and of
 * the ones on fonts. */
#include <string.h>
#include "gpi.h"

#define TEXT (PCCH)"some text"

static void strings(void)
{
    RECTL rcl = { 0, 0, 20, 10 };
    LONG steps[8] = { 4, 4, 4, 4, 4, 4, 4, 4 };
    POINTL at[9];

    P(GpiCharString, PMERR_INV_LENGTH_OR_COUNT, "a negative length, or no memory at the string", GpiCharString(hps, -1, TEXT) == GPI_ERROR && GpiCharString(hps, 4, NOWHERE) == GPI_ERROR);
    P(GpiCharStringAt, PMERR_INV_LENGTH_OR_COUNT, "a negative length, or no memory at the string", GpiCharStringAt(hps, &origin, -1, TEXT) == GPI_ERROR);
    P(GpiCharStringAt, PMERR_INV_COORDINATE, "no memory at the point", GpiCharStringAt(hps, NOWHERE, 4, TEXT) == GPI_ERROR);
    P(GpiCharStringPos, PMERR_INV_CHAR_POS_OPTIONS, "an option PM does not define", GpiCharStringPos(hps, NULL, 0x8000, 4, TEXT, NULL) == GPI_ERROR);
    P(GpiCharStringPos, PMERR_INV_LENGTH_OR_COUNT, "a negative length, or no memory at the string", GpiCharStringPos(hps, NULL, 0, -1, TEXT, NULL) == GPI_ERROR);
    P(GpiCharStringPos, PMERR_INV_RECT, "no memory at the rectangle it needs", GpiCharStringPos(hps, NULL, CHS_OPAQUE, 4, TEXT, NULL) == GPI_ERROR);
    P(GpiCharStringPosAt, PMERR_INV_CHAR_POS_OPTIONS, "an option PM does not define", GpiCharStringPosAt(hps, &origin, NULL, 0x8000, 4, TEXT, NULL) == GPI_ERROR);
    P(GpiCharStringPosAt, PMERR_INV_LENGTH_OR_COUNT, "a negative length, or no memory at the string", GpiCharStringPosAt(hps, &origin, NULL, 0, -1, TEXT, NULL) == GPI_ERROR);
    P(GpiCharStringPosAt, PMERR_INV_RECT, "no memory at the rectangle it needs", GpiCharStringPosAt(hps, &origin, NULL, CHS_OPAQUE, 4, TEXT, NULL) == GPI_ERROR);
    P(GpiCharStringPosAt, PMERR_INV_COORDINATE, "no memory at the point", GpiCharStringPosAt(hps, NOWHERE, &rcl, 0, 4, TEXT, NULL) == GPI_ERROR);
    P(GpiQueryCharStringPos, PMERR_INV_CHAR_POS_OPTIONS, "an option PM does not define", !GpiQueryCharStringPos(hps, 0x8000, 4, TEXT, NULL, at));
    P(GpiQueryCharStringPos, PMERR_INV_LENGTH_OR_COUNT, "a negative length, or no memory at the string", !GpiQueryCharStringPos(hps, 0, -1, TEXT, NULL, at));
    P(GpiQueryCharStringPosAt, PMERR_INV_CHAR_POS_OPTIONS, "an option PM does not define", !GpiQueryCharStringPosAt(hps, &origin, 0x8000, 4, TEXT, NULL, at));
    P(GpiQueryCharStringPosAt, PMERR_INV_LENGTH_OR_COUNT, "a negative length, or no memory at the string", !GpiQueryCharStringPosAt(hps, &origin, 0, -1, TEXT, steps, at));
    P(GpiQueryCharStringPosAt, PMERR_INV_COORDINATE, "no memory at the point", !GpiQueryCharStringPosAt(hps, NOWHERE, 0, 4, TEXT, NULL, at));
    P(GpiQueryTextBox, PMERR_INV_LENGTH_OR_COUNT, "a negative length, no memory at the string, or a negative number of points", !GpiQueryTextBox(hps, -1, (PCH)TEXT, TXTBOX_COUNT, at));
    P(GpiQueryTextBox, PMERR_INVALID_PARAMETERS, "no memory for the points", !GpiQueryTextBox(hps, 4, (PCH)TEXT, TXTBOX_COUNT, NOWHERE));
}

static void fonts(void)
{
    FATTRS font = { 0 };
    FONTMETRICS metrics;
    LONG widths[4], none = -1, two = 2, types[4], lcids[4];
    STR8 names[4];
    HBITMAP tag = a_bitmap(8, 8);
    font.usRecordLength = sizeof font;
    strcpy(font.szFacename, "Helv");

    P(GpiQueryWidthTable, PMERR_INV_FIRST_CHAR, "a negative or too large first character", !GpiQueryWidthTable(hps, -1, 4, widths));
    P(GpiQueryWidthTable, PMERR_INV_LENGTH_OR_COUNT, "a negative count", !GpiQueryWidthTable(hps, 'a', -1, widths));
    P(GpiQueryFontMetrics, PMERR_INV_LENGTH_OR_COUNT, "a negative length", !GpiQueryFontMetrics(hps, -1, &metrics));
    P(GpiQueryFontMetrics, PMERR_INVALID_PARAMETERS, "no memory for them", !GpiQueryFontMetrics(hps, sizeof metrics, NOWHERE));
    P(GpiQueryFonts, PMERR_INV_LENGTH_OR_COUNT, "a negative number of fonts, or length of their metrics", GpiQueryFonts(hps, QF_PUBLIC, NULL, &none, sizeof metrics, &metrics) == GPI_ALTERROR);
    P(GpiQueryFonts, PMERR_INVALID_PARAMETERS, "no memory for the metrics", GpiQueryFonts(hps, QF_PUBLIC, NULL, &two, sizeof metrics, NOWHERE) == GPI_ALTERROR);
    P(GpiQueryKerningPairs, PMERR_INV_LENGTH_OR_COUNT, "a negative count", GpiQueryKerningPairs(hps, -1, NULL) == GPI_ALTERROR);
    P(GpiQueryDefCharBox, PMERR_INVALID_PARAMETERS, "no memory for the box", !GpiQueryDefCharBox(hps, NOWHERE));

    P(GpiCreateLogFont, PMERR_INV_SETID, "an identifier other than 0 to 254", GpiCreateLogFont(hps, NULL, NO_LCID, &font) == GPI_ERROR);
    P(GpiCreateLogFont, PMERR_INV_FONT_ATTRS, "no attributes, or no memory at them", GpiCreateLogFont(hps, NULL, 7, NULL) == GPI_ERROR);
    needs("a bitmap's identifier", GpiSetBitmapId(hps, tag, 8));
    P(GpiCreateLogFont, PMERR_SETID_IN_USE, "the identifier is a bitmap's, or the marker or pattern set", GpiCreateLogFont(hps, NULL, 8, &font) == GPI_ERROR);
    needs("a font", GpiCreateLogFont(hps, NULL, 7, &font) != GPI_ERROR && GpiSetCharSet(hps, 7));
    P(GpiDeleteSetId, PMERR_INV_SETID, "an identifier other than -1 to 254", !GpiDeleteSetId(hps, NO_LCID));
    P(GpiDeleteSetId, PMERR_SETID_NOT_FOUND, "the identifier is nobody's", !GpiDeleteSetId(hps, UNUSED_LCID));
    P(GpiDeleteSetId, PMERR_SETID_IN_USE, "it is the character, marker or pattern set", !GpiDeleteSetId(hps, 7));
    P(GpiQueryLogicalFont, PMERR_INV_SETID, "an identifier other than 0 to 254, or nobody's", !GpiQueryLogicalFont(hps, NO_LCID, NULL, &font, sizeof font));
    P(GpiQueryLogicalFont, PMERR_INV_LENGTH_OR_COUNT, "a negative length", !GpiQueryLogicalFont(hps, 7, NULL, &font, -1));
    P(GpiQueryLogicalFont, PMERR_SETID_IN_USE, "the identifier is a bitmap's", !GpiQueryLogicalFont(hps, 8, NULL, &font, sizeof font));
    P(GpiQuerySetIds, PMERR_INV_LENGTH_OR_COUNT, "a negative count", !GpiQuerySetIds(hps, -1, types, names, lcids));
    P(GpiQuerySetIds, PMERR_INVALID_PARAMETERS, "no memory for them", !GpiQuerySetIds(hps, 2, NOWHERE, names, lcids));
    GpiSetCharSet(hps, LCID_DEFAULT);
    needs("no identifier left", GpiDeleteSetId(hps, 7) && GpiDeleteSetId(hps, 8) && GpiDeleteBitmap(tag));
}

void gpi_text(void)
{
    strings();
    fonts();
}
