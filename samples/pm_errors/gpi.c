/* SPDX-License-Identifier: GPL-3.0-or-later */
/* gpi.c - the errors of the calls that draw with GPI (ADR-0250), and what
 * their parts share. */
#include "gpi.h"

HDC memory;
HPS hps, micro;
HBITMAP canvas;
POINTL origin, some_points[8] = { {1, 1}, {9, 1}, {9, 9}, {1, 9}, {4, 4}, {6, 2}, {2, 6}, {5, 5} };

HBITMAP a_bitmap(LONG cx, LONG cy)
{
    BITMAPINFOHEADER2 bmp = { 0 };
    bmp.cbFix = sizeof bmp;
    bmp.cx = cx;
    bmp.cy = cy;
    bmp.cPlanes = 1;
    bmp.cBitCount = 24;
    return GpiCreateBitmap(hps, &bmp, 0, NULL, NULL);
}

HRGN a_region(void)
{
    RECTL rcl = { 0, 0, 10, 10 };
    return GpiCreateRegion(hps, 1, &rcl);
}

void a_path(void)
{
    GpiBeginPath(hps, 1);
    GpiMove(hps, &some_points[0]);
    GpiPolyLine(hps, 2, &some_points[1]);
    GpiCloseFigure(hps);
    needs("a path", GpiEndPath(hps));
}

void no_brackets(void)
{
    GpiEndArea(hps);
    GpiEndPath(hps);
}

static HPS space_on(HDC hdc, ULONG options)
{
    SIZEL none = { 0, 0 };
    return GpiCreatePS(hab, hdc, &none, PU_PELS | GPIA_ASSOC | options);
}

void graphics(void)
{
    HDC other = DevOpenDC(hab, OD_MEMORY, (PCSZ)"*", 0, NULL, NULLHANDLE);
    memory = DevOpenDC(hab, OD_MEMORY, (PCSZ)"*", 0, NULL, NULLHANDLE);
    hps = space_on(memory, 0);
    micro = space_on(other, GPIT_MICRO);
    needs("two spaces", hps != NULLHANDLE && micro != NULLHANDLE);
    canvas = a_bitmap(32, 32);
    needs("a bitmap in one", canvas != NULLHANDLE && GpiSetBitmap(hps, canvas) != HBM_ERROR);

    gpi_spaces();
    gpi_bitmaps();
    gpi_colors();
    gpi_attributes();
    gpi_figures();
    gpi_text();
    gpi_regions();
    gpi_segments();
    gpi_transforms();
    gpi_metafiles();

    needs("no space left", GpiSetBitmap(hps, NULLHANDLE) == canvas && GpiDeleteBitmap(canvas) && GpiDestroyPS(hps) && GpiDestroyPS(micro));
    needs("no device context left", DevCloseDC(memory) == DEV_OK && DevCloseDC(other) == DEV_OK);
}
