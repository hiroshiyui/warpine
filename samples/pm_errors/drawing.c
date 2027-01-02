/* SPDX-License-Identifier: GPL-3.0-or-later */
/* drawing.c - the errors of the calls that draw in windows. */
#include "pm_errors.h"

#define BAD_HPS ((HPS)BAD)

/* The calls that take a region: one that clips a space is busy. */
static void regions(HPS hps)
{
    RECTL rcl = { 0, 0, 10, 10 };
    HRGN region = GpiCreateRegion(hps, 1, &rcl), clip = GpiCreateRegion(hps, 1, &rcl), old;
    needs("two regions", region != NULLHANDLE && clip != NULLHANDLE);

    P(WinInvalidateRegion, PMERR_INVALID_HWND, "no such window", !WinInvalidateRegion(BAD_HWND, region, FALSE));
    P(WinInvalidateRegion, PMERR_INVALID_FLAG, "neither TRUE nor FALSE", !WinInvalidateRegion(client, region, 2));
    P(WinInvalidateRegion, PMERR_INV_HRGN, "no such region", !WinInvalidateRegion(client, (HRGN)BAD, FALSE));
    P(WinValidateRegion, PMERR_INVALID_HWND, "no such window", !WinValidateRegion(BAD_HWND, region, FALSE));
    P(WinValidateRegion, PMERR_INVALID_FLAG, "neither TRUE nor FALSE", !WinValidateRegion(client, region, 2));
    P(WinValidateRegion, PMERR_INV_HRGN, "no such region", !WinValidateRegion(client, (HRGN)BAD, FALSE));
    P(WinQueryUpdateRegion, PMERR_INVALID_HWND, "no such window", WinQueryUpdateRegion(BAD_HWND, region) == RGN_ERROR);
    P(WinQueryUpdateRegion, PMERR_INV_HRGN, "no such region", WinQueryUpdateRegion(client, (HRGN)BAD) == RGN_ERROR);
    P(WinQueryVisibleRegion, PMERR_INVALID_HWND, "no such window", WinQueryVisibleRegion(BAD_HWND, region) == RGN_ERROR);
    P(WinQueryVisibleRegion, PMERR_INV_HRGN, "no such region", WinQueryVisibleRegion(client, (HRGN)BAD) == RGN_ERROR);
    P(WinSetVisibleRegionNotify, PMERR_INVALID_HWND, "no such window", !WinSetVisibleRegionNotify(BAD_HWND, TRUE));
    P(WinScrollWindow, PMERR_INV_HRGN, "no such region", WinScrollWindow(client, 1, 0, NULL, NULL, (HRGN)BAD, NULL, 0) == RGN_ERROR);

    needs("a clip region", GpiSetClipRegion(hps, clip, &old) != RGN_ERROR);
    P(WinInvalidateRegion, PMERR_HRGN_BUSY, "it clips a space", !WinInvalidateRegion(client, clip, FALSE));
    P(WinValidateRegion, PMERR_HRGN_BUSY, "it clips a space", !WinValidateRegion(client, clip, FALSE));
    P(WinQueryUpdateRegion, PMERR_HRGN_BUSY, "it clips a space", WinQueryUpdateRegion(client, clip) == RGN_ERROR);
    P(WinQueryVisibleRegion, PMERR_HRGN_BUSY, "it clips a space", WinQueryVisibleRegion(client, clip) == RGN_ERROR);
    P(WinScrollWindow, PMERR_HRGN_BUSY, "it clips a space", WinScrollWindow(client, 1, 0, NULL, NULL, clip, NULL, 0) == RGN_ERROR);
    GpiSetClipRegion(hps, NULLHANDLE, &old);
    GpiDestroyRegion(hps, clip);
    GpiDestroyRegion(hps, region);
}

static HBITMAP picture(HPS hps)
{
    BITMAPINFOHEADER2 bmp = { 0 };
    bmp.cbFix = sizeof bmp;
    bmp.cx = 8;
    bmp.cy = 8;
    bmp.cPlanes = 1;
    bmp.cBitCount = 24;
    return GpiCreateBitmap(hps, &bmp, 0, NULL, NULL);
}

static void pictures(HPS hps)
{
    RECTL rcl = { 0, 0, 10, 10 };
    POINTL pt = { 0, 0 };
    HBITMAP hbm = picture(hps);
    HPOINTER arrow = WinQuerySysPointer(HWND_DESKTOP, SPTR_ARROW, FALSE);
    needs("a bitmap", hbm != NULLHANDLE);

    P(WinDrawBitmap, PMERR_INVALID_FLAG, "a flag PM does not define", !WinDrawBitmap(hps, hbm, NULL, &pt, 0, 0, 0x4000));
    P(WinDrawBitmap, PMERR_INV_HBITMAP, "no such bitmap", !WinDrawBitmap(hps, (HBITMAP)BAD, NULL, &pt, 0, 0, DBM_NORMAL));
    P(WinDrawBitmap, PMERR_INV_HPS, "no such space", !WinDrawBitmap(BAD_HPS, hbm, NULL, &pt, 0, 0, DBM_NORMAL));
    P(WinDrawBorder, PMERR_INVALID_FLAG, "a flag PM does not define", !WinDrawBorder(hps, &rcl, 1, 1, 0, 0, 0x40000000UL));
    P(WinDrawBorder, PMERR_INV_DRAW_BORDER_OPTION, "raised and depressed", !WinDrawBorder(hps, &rcl, 1, 1, 0, 0, DB_RAISED | DB_DEPRESSED));
    P(WinDrawBorder, PMERR_INV_HPS, "no such space", !WinDrawBorder(BAD_HPS, &rcl, 1, 1, 0, 0, DB_STANDARD));
    P(WinDrawPointer, PMERR_INVALID_HPTR, "no such pointer", !WinDrawPointer(hps, 0, 0, (HPOINTER)BAD, DP_NORMAL));
    P(WinDrawPointer, PMERR_INVALID_FLAG, "a flag PM does not define", !WinDrawPointer(hps, 0, 0, arrow, 0x4000));
    P(WinDrawPointer, PMERR_INV_HPS, "no such space", !WinDrawPointer(BAD_HPS, 0, 0, arrow, DP_NORMAL));
    P(WinDrawText, PMERR_INVALID_FLAG, "a flag PM does not define", WinDrawText(hps, -1, (PCCH)"text", &rcl, 0, 0, 0x40000000UL) == 0);
    P(WinDrawText, PMERR_INV_HPS, "no such space", WinDrawText(BAD_HPS, -1, (PCCH)"text", &rcl, 0, 0, DT_LEFT) == 0);
    P(WinFillRect, PMERR_INV_HPS, "no such space", !WinFillRect(BAD_HPS, &rcl, CLR_RED));
    P(WinInvertRect, PMERR_INV_HPS, "no such space", !WinInvertRect(BAD_HPS, &rcl));
    P(WinFillRect, PMERR_INVALID_PARAMETERS, "a rectangle that is nowhere", !WinFillRect(hps, (PRECTL)NOWHERE, CLR_RED));
    P(WinInvertRect, PMERR_INVALID_PARAMETERS, "a rectangle that is nowhere", !WinInvertRect(hps, (PRECTL)NOWHERE));
    GpiDeleteBitmap(hbm);
}

static void spaces(HPS hps)
{
    RECTL rcl = { 0, 0, 10, 10 };

    P(WinGetPS, PMERR_INVALID_HWND, "no such window", WinGetPS(BAD_HWND) == NULLHANDLE);
    P(WinGetClipPS, PMERR_INVALID_HWND, "no such window", WinGetClipPS(BAD_HWND, HWND_TOP, 0) == NULLHANDLE);
    P(WinGetClipPS, PMERR_INVALID_FLAG, "a flag PM does not define", WinGetClipPS(client, HWND_TOP, 0x40000000UL) == NULLHANDLE);
    P(WinBeginPaint, PMERR_INVALID_HWND, "no such window", WinBeginPaint(BAD_HWND, NULLHANDLE, NULL) == NULLHANDLE);
    P(WinBeginPaint, PMERR_INV_HPS, "no such space", WinBeginPaint(client, BAD_HPS, NULL) == NULLHANDLE);
    P(WinBeginPaint, PMERR_INVALID_PARAMETERS, "a rectangle that cannot be written",
      WinBeginPaint(client, NULLHANDLE, (PRECTL)nothing) == NULLHANDLE);
    P(WinEndPaint, PMERR_INV_HPS, "no such space", !WinEndPaint(BAD_HPS));
    P(WinReleasePS, PMERR_INV_HPS, "no such space", !WinReleasePS(BAD_HPS));
    P(WinOpenWindowDC, PMERR_INVALID_HWND, "no such window", WinOpenWindowDC(BAD_HWND) == NULLHANDLE);
    P(WinWindowFromDC, PMERR_INV_HDC, "no such device context", WinWindowFromDC((HDC)BAD) == NULLHANDLE);
    P(WinLockVisRegions, PMERR_INVALID_HWND, "no such desktop", !WinLockVisRegions(BAD_HWND, TRUE));
    P(WinInvalidateRect, PMERR_INVALID_HWND, "no such window", !WinInvalidateRect(BAD_HWND, &rcl, FALSE));
    P(WinInvalidateRect, PMERR_INVALID_FLAG, "neither TRUE nor FALSE", !WinInvalidateRect(client, &rcl, 2));
    P(WinValidateRect, PMERR_INVALID_HWND, "no such window", !WinValidateRect(BAD_HWND, &rcl, FALSE));
    P(WinValidateRect, PMERR_INVALID_FLAG, "neither TRUE nor FALSE", !WinValidateRect(client, &rcl, 2));
    P(WinExcludeUpdateRegion, PMERR_INVALID_HWND, "no such window", WinExcludeUpdateRegion(hps, BAD_HWND) == RGN_ERROR);
    P(WinExcludeUpdateRegion, PMERR_INV_HPS, "no such space", WinExcludeUpdateRegion(BAD_HPS, client) == RGN_ERROR);
    P(WinScrollWindow, PMERR_INVALID_HWND, "no such window", WinScrollWindow(BAD_HWND, 1, 0, NULL, NULL, NULLHANDLE, NULL, 0) == RGN_ERROR);
    P(WinScrollWindow, PMERR_INVALID_FLAG, "a flag PM does not define", WinScrollWindow(client, 1, 0, NULL, NULL, NULLHANDLE, NULL, 0x4000) == RGN_ERROR);
}

static void looks(void)
{
    CURSORINFO info;
    ULONG found, colour = 0, name = 0;
    CHAR font[20];

    P(WinCreateCursor, PMERR_INVALID_HWND, "no such window", !WinCreateCursor(BAD_HWND, 0, 0, 1, 1, CURSOR_SOLID, NULL));
    P(WinCreateCursor, PMERR_INVALID_FLAG, "a flag PM does not define", !WinCreateCursor(client, 0, 0, 1, 1, 0x4000, NULL));
    P(WinDestroyCursor, PMERR_INVALID_HWND, "no such window", !WinDestroyCursor(BAD_HWND));
    P(WinShowCursor, PMERR_INVALID_HWND, "no such window", !WinShowCursor(BAD_HWND, TRUE));
    P(WinQueryCursorInfo, PMERR_INVALID_HWND, "no such desktop", !WinQueryCursorInfo(BAD_HWND, &info));
    P(WinQueryPresParam, PMERR_INVALID_HWND, "no such window", WinQueryPresParam(BAD_HWND, PP_FONTNAMESIZE, 0, &found, sizeof font, font, 0) == 0);
    P(WinQueryPresParam, PMERR_INVALID_FLAG, "a flag PM does not define", WinQueryPresParam(client, PP_FONTNAMESIZE, 0, &found, sizeof font, font, 0x4000) == 0);
    CTLCOLOR ctl = { CCI_BACKGROUND, 0 };
    P(WinQueryControlColors, PMERR_INVALID_HWND, "no such window", !WinQueryControlColors(BAD_HWND, CCT_MENU, 0, 1, &ctl));
    P(WinQueryControlColors, PMERR_INVALID_FLAG, "a flag PM does not define", !WinQueryControlColors(client, CCT_MENU, 2, 1, &ctl));
    P(WinQueryControlColors, PMERR_PARAMETER_OUT_OF_RANGE, "no type of control", !WinQueryControlColors(client, CCT_MAXTYPE + 1, 0, 1, &ctl));
    P(WinSetControlColors, PMERR_INVALID_HWND, "no such window", !WinSetControlColors(BAD_HWND, CCT_MENU, 0, 1, &ctl));
    P(WinSetControlColors, PMERR_INVALID_FLAG, "a flag PM does not define", !WinSetControlColors(client, CCT_MENU, 2, 1, &ctl));
    P(WinSetControlColors, PMERR_PARAMETER_OUT_OF_RANGE, "no memory at the colours", !WinSetControlColors(client, CCT_MENU, 0, 1, NOWHERE));
    P(WinSetPresParam, PMERR_INVALID_HWND, "no such window", !WinSetPresParam(BAD_HWND, PP_FOREGROUNDCOLOR, sizeof colour, &colour));
    P(WinRemovePresParam, PMERR_INVALID_HWND, "no such window", !WinRemovePresParam(BAD_HWND, PP_FOREGROUNDCOLOR));
    (void)name;
}

void drawing(void)
{
    HPS hps = WinGetPS(client);
    needs("a presentation space", hps != NULLHANDLE);
    spaces(hps);
    regions(hps);
    pictures(hps);
    looks();
    WinReleasePS(hps);
}

void drawing_without_queue(void)
{
    CTLCOLOR color = { CCI_BACKGROUND, CCV_DEFAULT };
    P(WinSetControlColors, PMERR_NO_MSG_QUEUE, "no message queue", !WinSetControlColors(HWND_DESKTOP, CCT_MENU, CCF_APPLICATION, 1, &color));
    CURSORINFO info;
    P(WinCreateCursor, PMERR_NO_MSG_QUEUE, "a thread without a queue", !WinCreateCursor(client, 0, 0, 1, 1, CURSOR_SOLID, NULL));
    P(WinDestroyCursor, PMERR_NO_MSG_QUEUE, "a thread without a queue", !WinDestroyCursor(client));
    P(WinShowCursor, PMERR_NO_MSG_QUEUE, "a thread without a queue", !WinShowCursor(client, TRUE));
    P(WinQueryCursorInfo, PMERR_NO_MSG_QUEUE, "a thread without a queue", !WinQueryCursorInfo(HWND_DESKTOP, &info));
}
