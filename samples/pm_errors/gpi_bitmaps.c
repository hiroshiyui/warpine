/* SPDX-License-Identifier: GPL-3.0-or-later */
/* gpi_bitmaps.c - the errors of the calls on bitmaps, and of the ones that
 * move bits. */
#include "gpi.h"

static BITMAPINFOHEADER2 header(LONG cx, LONG cy, USHORT bits)
{
    BITMAPINFOHEADER2 bmp = { 0 };
    bmp.cbFix = sizeof bmp;
    bmp.cx = cx;
    bmp.cy = cy;
    bmp.cPlanes = 1;
    bmp.cBitCount = bits;
    return bmp;
}

static void bitmaps(HPS window)
{
    static BYTE bits[8 * 8 * 4];
    BITMAPINFOHEADER2 good = header(8, 8, 24), odd = header(8, 8, 5), wild = header(8, 8, 24);
    BITMAPINFOHEADER old = { 0 };
    LONG formats[4];
    SIZEL size = { 1, 1 };
    HBITMAP hbm = a_bitmap(8, 8), tag = a_bitmap(8, 8);
    needs("two bitmaps", hbm != NULLHANDLE && tag != NULLHANDLE);

    P(GpiCreateBitmap, PMERR_INV_INFO_TABLE, "a header PM does not know, or a number of bits other than 1, 4, 8 and 24", GpiCreateBitmap(hps, &odd, 0, NULL, NULL) == GPI_ERROR);
    P(GpiCreateBitmap, PMERR_INV_USAGE_PARM, "an option PM does not define", GpiCreateBitmap(hps, &good, 0x10, NULL, NULL) == GPI_ERROR);
    P(GpiCreateBitmap, PMERR_INVALID_PARAMETERS, "no memory at the bits", GpiCreateBitmap(hps, &good, CBM_INIT, NO_MEMORY, (PBITMAPINFO2)&good) == GPI_ERROR);
    P(GpiLoadBitmap, PMERR_BITMAP_NOT_FOUND, "no such resource, or one that is no bitmap", GpiLoadBitmap(hps, NULLHANDLE, 999, 0, 0) == GPI_ERROR);
    P(GpiLoadBitmap, PMERR_INV_BITMAP_DIMENSION, "a negative size", GpiLoadBitmap(hps, NULLHANDLE, 999, -1, 0) == GPI_ERROR);

    P(GpiSetBitmap, PMERR_INV_HBITMAP, "no such bitmap", GpiSetBitmap(hps, BAD_HBM) == HBM_ERROR);
    P(GpiSetBitmap, PMERR_BITMAP_IN_USE, "it is selected already, or has a local identifier", GpiSetBitmap(micro, canvas) == HBM_ERROR);
    P(GpiSetBitmap, PMERR_INCORRECT_DC_TYPE, "the space's device context is not a memory one", GpiSetBitmap(window, hbm) == HBM_ERROR);
    P(GpiDeleteBitmap, PMERR_INV_HBITMAP, "no such bitmap", !GpiDeleteBitmap(BAD_HBM));
    P(GpiDeleteBitmap, PMERR_BITMAP_IS_SELECTED, "it is selected into a space", !GpiDeleteBitmap(canvas));
    P(GpiSetBitmapDimension, PMERR_INV_HBITMAP, "no such bitmap", !GpiSetBitmapDimension(BAD_HBM, &size));
    P(GpiQueryBitmapDimension, PMERR_INV_HBITMAP, "no such bitmap", !GpiQueryBitmapDimension(BAD_HBM, &size));
    P(GpiSetBitmapId, PMERR_INV_SETID, "an identifier other than 1 to 254", !GpiSetBitmapId(hps, tag, NO_LCID));
    P(GpiSetBitmapId, PMERR_INV_HBITMAP, "no such bitmap", !GpiSetBitmapId(hps, BAD_HBM, 5));
    P(GpiSetBitmapId, PMERR_BITMAP_IN_USE, "it is selected into a space", !GpiSetBitmapId(hps, canvas, 5));
    needs("a bitmap with an identifier", GpiSetBitmapId(hps, tag, 5) && GpiSetPatternSet(hps, 5));
    P(GpiSetBitmapId, PMERR_SETID_IN_USE, "the identifier is a font's, or the pattern set", !GpiSetBitmapId(hps, hbm, 5));
    P(GpiQueryBitmapHandle, PMERR_INV_SETID, "an identifier other than 1 to 254", GpiQueryBitmapHandle(hps, NO_LCID) == GPI_ERROR);
    P(GpiQueryBitmapHandle, PMERR_ID_HAS_NO_BITMAP, "the identifier is no bitmap's", GpiQueryBitmapHandle(hps, UNUSED_LCID) == GPI_ERROR);
    GpiSetPatternSet(hps, LCID_DEFAULT);
    GpiDeleteSetId(hps, 5);

    wild.cbFix = 5;
    P(GpiQueryBitmapInfoHeader, PMERR_INV_HBITMAP, "no such bitmap", !GpiQueryBitmapInfoHeader(BAD_HBM, &good));
    P(GpiQueryBitmapInfoHeader, PMERR_INVALID_PARAMETERS, "a length of the header PM does not know", !GpiQueryBitmapInfoHeader(hbm, &wild));
    P(GpiQueryBitmapParameters, PMERR_INV_HBITMAP, "no such bitmap", !GpiQueryBitmapParameters(BAD_HBM, &old));
    P(GpiQueryBitmapParameters, PMERR_INVALID_PARAMETERS, "no memory for the header", !GpiQueryBitmapParameters(hbm, NOWHERE));
    P(GpiQueryDeviceBitmapFormats, PMERR_INV_LENGTH_OR_COUNT, "an odd or no number of elements", !GpiQueryDeviceBitmapFormats(hps, 3, formats));
    P(GpiQueryDeviceBitmapFormats, PMERR_INVALID_PARAMETERS, "no memory for them", !GpiQueryDeviceBitmapFormats(hps, 2, NOWHERE));

    good = header(32, 32, 24);
    P(GpiQueryBitmapBits, PMERR_INCORRECT_DC_TYPE, "the space's device context is not a memory one", GpiQueryBitmapBits(window, 0, 1, bits, (PBITMAPINFO2)&good) == GPI_ALTERROR);
    P(GpiQueryBitmapBits, PMERR_NO_BITMAP_SELECTED, "no bitmap is selected", GpiQueryBitmapBits(micro, 0, 1, bits, (PBITMAPINFO2)&good) == GPI_ALTERROR);
    P(GpiQueryBitmapBits, PMERR_INV_SCAN_START, "a negative line to start with", GpiQueryBitmapBits(hps, -1, 1, bits, (PBITMAPINFO2)&good) == GPI_ALTERROR);
    P(GpiQueryBitmapBits, PMERR_INV_LENGTH_OR_COUNT, "a negative number of lines", GpiQueryBitmapBits(hps, 0, -1, bits, (PBITMAPINFO2)&good) == GPI_ALTERROR);
    P(GpiQueryBitmapBits, PMERR_INV_INFO_TABLE, "a format PM does not know", GpiQueryBitmapBits(hps, 0, 1, bits, (PBITMAPINFO2)&odd) == GPI_ALTERROR);
    P(GpiQueryBitmapBits, PMERR_INVALID_PARAMETERS, "no memory for the bits", GpiQueryBitmapBits(hps, 0, 1, NO_MEMORY, (PBITMAPINFO2)&good) == GPI_ALTERROR);
    P(GpiSetBitmapBits, PMERR_INCORRECT_DC_TYPE, "the space's device context is not a memory one", GpiSetBitmapBits(window, 0, 1, bits, (PBITMAPINFO2)&good) == GPI_ALTERROR);
    P(GpiSetBitmapBits, PMERR_NO_BITMAP_SELECTED, "no bitmap is selected", GpiSetBitmapBits(micro, 0, 1, bits, (PBITMAPINFO2)&good) == GPI_ALTERROR);
    P(GpiSetBitmapBits, PMERR_INV_SCAN_START, "a negative line to start with", GpiSetBitmapBits(hps, -1, 1, bits, (PBITMAPINFO2)&good) == GPI_ALTERROR);
    P(GpiSetBitmapBits, PMERR_INV_LENGTH_OR_COUNT, "a negative number of lines", GpiSetBitmapBits(hps, 0, -1, bits, (PBITMAPINFO2)&good) == GPI_ALTERROR);
    P(GpiSetBitmapBits, PMERR_INV_INFO_TABLE, "a format PM does not know", GpiSetBitmapBits(hps, 0, 1, bits, (PBITMAPINFO2)&odd) == GPI_ALTERROR);
    P(GpiSetBitmapBits, PMERR_INVALID_PARAMETERS, "no memory at the bits", GpiSetBitmapBits(hps, 0, 1, NOWHERE, (PBITMAPINFO2)&good) == GPI_ALTERROR);
    needs("no bitmap left", GpiDeleteBitmap(hbm) && GpiDeleteBitmap(tag));
}

/* Copying from a space, a bitmap and memory: the same rules. */
static void transfers(HPS window)
{
    static BYTE bits[8 * 8 * 4];
    BITMAPINFOHEADER2 good = header(8, 8, 24), odd = header(8, 8, 5);
    PBITMAPINFO2 info = (PBITMAPINFO2)&good;
    POINTL pt[4] = { {0, 0}, {4, 4}, {0, 0}, {4, 4} };
    HBITMAP hbm = a_bitmap(8, 8);
    HDC information = DevOpenDC(hab, OD_INFO, (PCSZ)"*", 0, NULL, NULLHANDLE);
    SIZEL none = { 0, 0 };
    HPS asking = GpiCreatePS(hab, information, &none, PU_PELS | GPIA_ASSOC);
    needs("a space on an information device context", asking != NULLHANDLE && hbm != NULLHANDLE);

    P(GpiBitBlt, PMERR_INV_LENGTH_OR_COUNT, "fewer than 2 points, or more than 4", GpiBitBlt(hps, hps, 1, pt, ROP_SRCCOPY, BBO_IGNORE) == GPI_ERROR);
    P(GpiBitBlt, PMERR_INV_BITBLT_MIX, "a mix past 8 bits", GpiBitBlt(hps, hps, 3, pt, 0x100, BBO_IGNORE) == GPI_ERROR);
    P(GpiBitBlt, PMERR_INV_BITBLT_STYLE, "an option PM does not define", GpiBitBlt(hps, hps, 3, pt, ROP_SRCCOPY, 0x10) == GPI_ERROR);
    P(GpiBitBlt, PMERR_INV_COORDINATE, "no memory at the points", GpiBitBlt(hps, hps, 3, NOWHERE, ROP_SRCCOPY, BBO_IGNORE) == GPI_ERROR);
    P(GpiBitBlt, PMERR_NO_BITMAP_SELECTED, "a memory device context without a bitmap, on either side", GpiBitBlt(hps, micro, 3, pt, ROP_SRCCOPY, BBO_IGNORE) == GPI_ERROR && GpiBitBlt(micro, hps, 3, pt, ROP_SRCCOPY, BBO_IGNORE) == GPI_ERROR);
    P(GpiBitBlt, PMERR_INCORRECT_DC_TYPE, "a device context for information only", GpiBitBlt(asking, hps, 3, pt, ROP_SRCCOPY, BBO_IGNORE) == GPI_ERROR);

    P(GpiWCBitBlt, PMERR_INV_LENGTH_OR_COUNT, "fewer than 3 points, or more than 4", GpiWCBitBlt(hps, hbm, 2, pt, ROP_SRCCOPY, BBO_IGNORE) == GPI_ERROR);
    P(GpiWCBitBlt, PMERR_INV_BITBLT_MIX, "a mix past 8 bits", GpiWCBitBlt(hps, hbm, 4, pt, 0x100, BBO_IGNORE) == GPI_ERROR);
    P(GpiWCBitBlt, PMERR_INV_BITBLT_STYLE, "an option PM does not define", GpiWCBitBlt(hps, hbm, 4, pt, ROP_SRCCOPY, 0x10) == GPI_ERROR);
    P(GpiWCBitBlt, PMERR_INV_COORDINATE, "no memory at the points", GpiWCBitBlt(hps, hbm, 4, NOWHERE, ROP_SRCCOPY, BBO_IGNORE) == GPI_ERROR);
    P(GpiWCBitBlt, PMERR_INV_HBITMAP, "no such bitmap", GpiWCBitBlt(hps, BAD_HBM, 4, pt, ROP_SRCCOPY, BBO_IGNORE) == GPI_ERROR);
    P(GpiWCBitBlt, PMERR_NO_BITMAP_SELECTED, "a memory device context without a bitmap to draw on", GpiWCBitBlt(micro, hbm, 4, pt, ROP_SRCCOPY, BBO_IGNORE) == GPI_ERROR);
    P(GpiWCBitBlt, PMERR_INCORRECT_DC_TYPE, "a device context for information only", GpiWCBitBlt(asking, hbm, 4, pt, ROP_SRCCOPY, BBO_IGNORE) == GPI_ERROR);

    P(GpiDrawBits, PMERR_INV_LENGTH_OR_COUNT, "fewer than 3 points, or more than 4", GpiDrawBits(hps, bits, info, 2, pt, ROP_SRCCOPY, BBO_IGNORE) == GPI_ERROR);
    P(GpiDrawBits, PMERR_INV_BITBLT_MIX, "a mix past 8 bits", GpiDrawBits(hps, bits, info, 4, pt, 0x100, BBO_IGNORE) == GPI_ERROR);
    P(GpiDrawBits, PMERR_INV_BITBLT_STYLE, "an option PM does not define", GpiDrawBits(hps, bits, info, 4, pt, ROP_SRCCOPY, 0x10) == GPI_ERROR);
    P(GpiDrawBits, PMERR_INV_COORDINATE, "no memory at the points", GpiDrawBits(hps, bits, info, 4, NOWHERE, ROP_SRCCOPY, BBO_IGNORE) == GPI_ERROR);
    P(GpiDrawBits, PMERR_INV_INFO_TABLE, "a format PM does not know", GpiDrawBits(hps, bits, (PBITMAPINFO2)&odd, 4, pt, ROP_SRCCOPY, BBO_IGNORE) == GPI_ERROR);
    P(GpiDrawBits, PMERR_INVALID_PARAMETERS, "no memory at the bits", GpiDrawBits(hps, NOWHERE, info, 4, pt, ROP_SRCCOPY, BBO_IGNORE) == GPI_ERROR);
    P(GpiDrawBits, PMERR_NO_BITMAP_SELECTED, "a memory device context without a bitmap to draw on", GpiDrawBits(micro, bits, info, 4, pt, ROP_SRCCOPY, BBO_IGNORE) == GPI_ERROR);
    P(GpiDrawBits, PMERR_INCORRECT_DC_TYPE, "a device context for information only", GpiDrawBits(asking, bits, info, 4, pt, ROP_SRCCOPY, BBO_IGNORE) == GPI_ERROR);
    needs("the other two kinds of space", window != NULLHANDLE && GpiDestroyPS(asking) && DevCloseDC(information) == DEV_OK && GpiDeleteBitmap(hbm));
}

static void images(void)
{
    static BYTE bits[8] = { 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55 };
    SIZEL size = { 8, 8 }, wide = { 2041, 1 };
    POINTL far_away = { 5000, 5000 };
    RECTL inside = { 0, 0, 5, 5 };

    P(GpiImage, PMERR_INV_IMAGE_FORMAT, "a format other than 0", GpiImage(hps, 1, &size, 8, bits) == GPI_ERROR);
    P(GpiImage, PMERR_INV_IMAGE_DIMENSION, "a negative size, or more than 2040 pels in a row", GpiImage(hps, 0, &wide, 256, bits) == GPI_ERROR);
    P(GpiImage, PMERR_INV_IMAGE_DATA_LENGTH, "a length that is not the size's", GpiImage(hps, 0, &size, 7, bits) == GPI_ERROR);

    P(GpiQueryPel, PMERR_INV_COORDINATE, "no memory at the point", GpiQueryPel(hps, NOWHERE) == GPI_ALTERROR);
    P(GpiQueryPel, PMERR_PEL_NOT_AVAILABLE, "a point outside the bitmap", GpiQueryPel(hps, &far_away) == GPI_ALTERROR);
    P(GpiQueryPel, PMERR_NO_BITMAP_SELECTED, "no bitmap is selected", GpiQueryPel(micro, &origin) == GPI_ALTERROR);
    P(GpiSetPel, PMERR_INV_COORDINATE, "no memory at the point", GpiSetPel(hps, NOWHERE) == GPI_ERROR);

    GpiErase(hps);
    GpiMove(hps, &some_points[4]);
    P(GpiFloodFill, PMERR_INV_FLOOD_FILL_OPTIONS, "neither `FF_BOUNDARY` nor `FF_SURFACE`", GpiFloodFill(hps, 7, CLR_RED) == GPI_ERROR);
    P(GpiFloodFill, PMERR_INV_COLOR_ATTR, "an index the colour table lacks", GpiFloodFill(hps, FF_BOUNDARY, -100) == GPI_ERROR);
    P(GpiFloodFill, PMERR_NO_FILL, "the first point has the boundary's colour, or not the surface's", GpiFloodFill(hps, FF_SURFACE, CLR_RED) == GPI_ERROR);
    GpiSetCurrentPosition(hps, &far_away);
    P(GpiFloodFill, PMERR_START_POINT_CLIPPED, "the first point is clipped away", GpiFloodFill(hps, FF_BOUNDARY, CLR_RED) == GPI_ERROR);
    needs("a clip rectangle", GpiExcludeClipRectangle(hps, &inside) != RGN_ERROR);
    P(GpiQueryPel, PMERR_PEL_IS_CLIPPED, "a point outside the window, or clipped away", GpiQueryPel(hps, &origin) == GPI_ALTERROR);
    needs("the space as it was", GpiResetPS(hps, GRES_ALL));
}

void gpi_bitmaps(void)
{
    HPS window = WinGetPS(client);
    bitmaps(window);
    transfers(window);
    images();
    WinReleasePS(window);
}
