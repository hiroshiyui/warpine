/* SPDX-License-Identifier: GPL-3.0-or-later */
/* gpi_colors.c - the errors of the calls on colour tables and palettes. */
#include "gpi.h"

static void color_tables(void)
{
    LONG colors[4] = { 0x000000, 0xFF0000, 0x00FF00, 0x0000FF }, wild[1] = { 0x01000000 };

    P(GpiCreateLogColorTable, PMERR_INV_COLOR_OPTIONS, "an option PM does not define", !GpiCreateLogColorTable(hps, 0x100, LCOLF_CONSECRGB, 0, 4, colors));
    P(GpiCreateLogColorTable, PMERR_INV_COLOR_FORMAT, "a format PM does not define", !GpiCreateLogColorTable(hps, 0, 9, 0, 4, colors));
    P(GpiCreateLogColorTable, PMERR_INV_LENGTH_OR_COUNT, "a negative count, or an odd one of index and colour pairs", !GpiCreateLogColorTable(hps, 0, LCOLF_INDRGB, 0, 3, colors));
    P(GpiCreateLogColorTable, PMERR_INV_COLOR_START_INDEX, "a negative index to start with", !GpiCreateLogColorTable(hps, 0, LCOLF_CONSECRGB, -1, 4, colors));
    P(GpiCreateLogColorTable, PMERR_INV_COLOR_DATA, "a colour with its high byte set, or no memory at the table", !GpiCreateLogColorTable(hps, 0, LCOLF_CONSECRGB, 0, 1, wild) && !GpiCreateLogColorTable(hps, 0, LCOLF_CONSECRGB, 0, 4, NOWHERE));

    P(GpiQueryColorData, PMERR_INV_LENGTH_OR_COUNT, "a negative count", !GpiQueryColorData(hps, -1, colors));
    P(GpiQueryColorIndex, PMERR_INV_COLOR_OPTIONS, "an option PM does not define", GpiQueryColorIndex(hps, 0x100, 0) == GPI_ALTERROR);
    P(GpiQueryColorIndex, PMERR_INV_RGBCOLOR, "a colour with its high byte set", GpiQueryColorIndex(hps, 0, 0x01000000) == GPI_ALTERROR);
    P(GpiQueryNearestColor, PMERR_INV_COLOR_OPTIONS, "an option PM does not define", GpiQueryNearestColor(hps, 0x100, 0) == GPI_ALTERROR);
    P(GpiQueryNearestColor, PMERR_INV_RGBCOLOR, "a colour with its high byte set", GpiQueryNearestColor(hps, 0, 0x01000000) == GPI_ALTERROR);
    P(GpiQueryRGBColor, PMERR_INV_COLOR_OPTIONS, "an option PM does not define", GpiQueryRGBColor(hps, 0x100, 1) == GPI_ALTERROR);
    P(GpiQueryRGBColor, PMERR_INV_COLOR_INDEX, "a negative index that is no `CLR_*`, or `CLR_DEFAULT`; one the table lacks is taken as a colour", GpiQueryRGBColor(hps, 0, -100) == GPI_ALTERROR);
    P(GpiQueryRealColors, PMERR_INV_COLOR_OPTIONS, "an option PM does not define", GpiQueryRealColors(hps, 0x100, 0, 4, colors) == GPI_ALTERROR);
    P(GpiQueryRealColors, PMERR_INV_COLOR_START_INDEX, "a negative index to start with, or one past the last", GpiQueryRealColors(hps, 0, -1, 4, colors) == GPI_ALTERROR);
    P(GpiQueryRealColors, PMERR_INV_LENGTH_OR_COUNT, "a negative count", GpiQueryRealColors(hps, 0, 0, -1, colors) == GPI_ALTERROR);
    P(GpiQueryLogColorTable, PMERR_INV_COLOR_OPTIONS, "an option PM does not define", GpiQueryLogColorTable(hps, 0x100, 0, 4, colors) == GPI_ALTERROR);
    P(GpiQueryLogColorTable, PMERR_INV_COLOR_START_INDEX, "a negative index to start with", GpiQueryLogColorTable(hps, 0, -1, 4, colors) == GPI_ALTERROR);
    P(GpiQueryLogColorTable, PMERR_INV_LENGTH_OR_COUNT, "a negative count", GpiQueryLogColorTable(hps, 0, 0, -1, colors) == GPI_ALTERROR);
}

static void palettes(void)
{
    ULONG colors[4] = { 0x000000, 0xFF0000, 0x00FF00, 0x0000FF }, wild[1] = { 0x10000000 }, told[4];
    LONG table[4];
    HPAL hpal = GpiCreatePalette(hab, 0, LCOLF_CONSECRGB, 4, colors);
    needs("a palette", hpal != NULLHANDLE);

    P(GpiCreatePalette, PMERR_INV_COLOR_OPTIONS, "an option PM does not define", GpiCreatePalette(hab, 0x100, LCOLF_CONSECRGB, 4, colors) == GPI_ERROR);
    P(GpiCreatePalette, PMERR_INV_COLOR_FORMAT, "a format other than `LCOLF_CONSECRGB`", GpiCreatePalette(hab, 0, LCOLF_INDRGB, 4, colors) == GPI_ERROR);
    P(GpiCreatePalette, PMERR_INV_LENGTH_OR_COUNT, "no entries, or more than 4096", GpiCreatePalette(hab, 0, LCOLF_CONSECRGB, 0, colors) == GPI_ERROR);
    P(GpiCreatePalette, PMERR_INV_COLOR_DATA, "an entry with a flag PM does not define", GpiCreatePalette(hab, 0, LCOLF_CONSECRGB, 1, wild) == GPI_ERROR);
    P(GpiCreatePalette, PMERR_INVALID_PARAMETERS, "no memory at the entries", GpiCreatePalette(hab, 0, LCOLF_CONSECRGB, 4, NOWHERE) == GPI_ERROR);

    P(GpiSetPaletteEntries, PMERR_INV_HPAL, "no such palette", !GpiSetPaletteEntries(BAD_HPAL, LCOLF_CONSECRGB, 0, 4, colors));
    P(GpiSetPaletteEntries, PMERR_INV_COLOR_FORMAT, "a format other than `LCOLF_CONSECRGB`", !GpiSetPaletteEntries(hpal, LCOLF_INDRGB, 0, 4, colors));
    P(GpiSetPaletteEntries, PMERR_INV_COLOR_START_INDEX, "an index past the palette's end", !GpiSetPaletteEntries(hpal, LCOLF_CONSECRGB, 9, 1, colors));
    P(GpiSetPaletteEntries, PMERR_INV_LENGTH_OR_COUNT, "more entries than the palette has from there", !GpiSetPaletteEntries(hpal, LCOLF_CONSECRGB, 2, 4, colors));
    P(GpiSetPaletteEntries, PMERR_INV_COLOR_DATA, "an entry with a flag PM does not define", !GpiSetPaletteEntries(hpal, LCOLF_CONSECRGB, 0, 1, wild));
    P(GpiSetPaletteEntries, PMERR_INVALID_PARAMETERS, "no memory at the entries", !GpiSetPaletteEntries(hpal, LCOLF_CONSECRGB, 0, 4, NOWHERE));
    P(GpiAnimatePalette, PMERR_INV_HPAL, "no such palette", GpiAnimatePalette(BAD_HPAL, LCOLF_CONSECRGB, 0, 4, colors) == PAL_ERROR);
    P(GpiAnimatePalette, PMERR_INV_COLOR_FORMAT, "a format other than `LCOLF_CONSECRGB`", GpiAnimatePalette(hpal, LCOLF_INDRGB, 0, 4, colors) == PAL_ERROR);
    P(GpiAnimatePalette, PMERR_INV_COLOR_START_INDEX, "an index past the palette's end", GpiAnimatePalette(hpal, LCOLF_CONSECRGB, 9, 1, colors) == PAL_ERROR);
    P(GpiAnimatePalette, PMERR_INV_LENGTH_OR_COUNT, "more entries than the palette has from there", GpiAnimatePalette(hpal, LCOLF_CONSECRGB, 2, 4, colors) == PAL_ERROR);
    P(GpiAnimatePalette, PMERR_INV_COLOR_DATA, "an entry with a flag PM does not define", GpiAnimatePalette(hpal, LCOLF_CONSECRGB, 0, 1, wild) == PAL_ERROR);
    P(GpiAnimatePalette, PMERR_INVALID_PARAMETERS, "no memory at the entries", GpiAnimatePalette(hpal, LCOLF_CONSECRGB, 0, 4, NOWHERE) == PAL_ERROR);

    P(GpiQueryPaletteInfo, PMERR_INV_HPAL, "no such palette", GpiQueryPaletteInfo(BAD_HPAL, hps, 0, 0, 4, told) == PAL_ERROR);
    P(GpiQueryPaletteInfo, PMERR_INV_COLOR_OPTIONS, "an option PM does not define", GpiQueryPaletteInfo(hpal, hps, 0x100, 0, 4, told) == PAL_ERROR);
    P(GpiQueryPaletteInfo, PMERR_INV_COLOR_START_INDEX, "an index past the palette's end", GpiQueryPaletteInfo(hpal, hps, 0, 9, 4, told) == PAL_ERROR);
    P(GpiQueryPaletteInfo, PMERR_INV_LENGTH_OR_COUNT, "a negative count", GpiQueryPaletteInfo(hpal, hps, 0, 0, (ULONG)-1, told) == PAL_ERROR);
    P(GpiQueryPaletteInfo, PMERR_INVALID_PARAMETERS, "no memory for the entries", GpiQueryPaletteInfo(hpal, hps, 0, 0, 4, NOWHERE) == PAL_ERROR);
    P(GpiQueryNearestPaletteIndex, PMERR_INV_HPAL, "no such palette", GpiQueryNearestPaletteIndex(BAD_HPAL, 0) == PAL_ERROR);
    P(GpiResizePalette, PMERR_INV_HPAL, "no such palette", !GpiResizePalette(BAD_HPAL, 8));
    P(GpiResizePalette, PMERR_INV_LENGTH_OR_COUNT, "no entries, or more than 4096", !GpiResizePalette(hpal, 0));

    P(GpiSelectPalette, PMERR_INV_HPAL, "no such palette", GpiSelectPalette(hps, BAD_HPAL) == (HPAL)PAL_ERROR);
    needs("the palette selected", GpiSelectPalette(hps, hpal) != (HPAL)PAL_ERROR);
    P(GpiDeletePalette, PMERR_INV_HPAL, "no such palette", !GpiDeletePalette(BAD_HPAL));
    P(GpiDeletePalette, PMERR_PALETTE_SELECTED, "it is selected into a space", !GpiDeletePalette(hpal));
    P(GpiCreateLogColorTable, PMERR_PALETTE_SELECTED, "the space has a palette instead", !GpiCreateLogColorTable(hps, LCOL_RESET, LCOLF_DEFAULT, 0, 0, NULL));
    P(GpiQueryLogColorTable, PMERR_PALETTE_SELECTED, "the space has a palette instead", GpiQueryLogColorTable(hps, 0, 0, 4, table) == GPI_ALTERROR);
    GpiBeginArea(hps, BA_NOBOUNDARY);
    P(GpiSelectPalette, PMERR_INV_IN_AREA, "the space builds an area", GpiSelectPalette(hps, NULLHANDLE) == (HPAL)PAL_ERROR);
    P(GpiSetPaletteEntries, PMERR_INV_IN_AREA, "a space it is selected into builds an area", !GpiSetPaletteEntries(hpal, LCOLF_CONSECRGB, 0, 4, colors));
    P(GpiAnimatePalette, PMERR_INV_IN_AREA, "a space it is selected into builds an area", GpiAnimatePalette(hpal, LCOLF_CONSECRGB, 0, 4, colors) == PAL_ERROR);
    no_brackets();
    needs("no palette left", GpiSelectPalette(hps, NULLHANDLE) == hpal && GpiDeletePalette(hpal));
}

void gpi_colors(void)
{
    color_tables();
    palettes();
}
