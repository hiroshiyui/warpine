/* SPDX-License-Identifier: GPL-3.0-or-later */
/* names.c - the errors of the calls on pointers, atoms, strings and the
 * clipboard. */
#include "pm_errors.h"

#define BAD_TABLE  ((HATOMTABLE)BAD)
#define NO_PAGE    7777 /* a code page nobody has */

static void pointers(void)
{
    BITMAPINFOHEADER2 bmp = { 0 };
    POINTERINFO info = { 0 };
    HPS hps = WinGetPS(client);
    HBITMAP odd;

    bmp.cbFix = sizeof bmp;
    bmp.cx = 8;
    bmp.cy = 7; /* a pointer's masks are two of a height: it is even */
    bmp.cPlanes = 1;
    bmp.cBitCount = 1;
    odd = GpiCreateBitmap(hps, &bmp, 0, NULL, NULL);
    WinReleasePS(hps);
    needs("a bitmap", odd != NULLHANDLE);

    P(WinCreatePointer, PMERR_INVALID_HWND, "no such desktop", WinCreatePointer(BAD_HWND, odd, TRUE, 0, 0) == NULLHANDLE);
    P(WinCreatePointer, PMERR_INV_HBITMAP, "no such bitmap", WinCreatePointer(HWND_DESKTOP, (HBITMAP)BAD, TRUE, 0, 0) == NULLHANDLE);
    P(WinCreatePointer, PMERR_INVALID_PARAMETERS, "an odd height", WinCreatePointer(HWND_DESKTOP, odd, TRUE, 0, 0) == NULLHANDLE);
    info.fPointer = TRUE;
    info.hbmPointer = odd;
    P(WinCreatePointerIndirect, PMERR_INVALID_HWND, "no such desktop", WinCreatePointerIndirect(BAD_HWND, &info) == NULLHANDLE);
    P(WinCreatePointerIndirect, PMERR_INVALID_PARAMETERS, "an odd height", WinCreatePointerIndirect(HWND_DESKTOP, &info) == NULLHANDLE);
    info.hbmPointer = (HBITMAP)BAD;
    P(WinCreatePointerIndirect, PMERR_INV_HBITMAP, "no such bitmap", WinCreatePointerIndirect(HWND_DESKTOP, &info) == NULLHANDLE);
    P(WinDestroyPointer, PMERR_INVALID_HPTR, "no such pointer", !WinDestroyPointer((HPOINTER)BAD));
    P(WinQueryPointerInfo, PMERR_INVALID_HPTR, "no such pointer", !WinQueryPointerInfo((HPOINTER)BAD, &info));
    P(WinLoadPointer, PMERR_INVALID_HWND, "no such desktop", WinLoadPointer(BAD_HWND, NULLHANDLE, 1) == NULLHANDLE);
    P(WinLoadPointer, PMERR_RESOURCE_NOT_FOUND, "no such resource", WinLoadPointer(HWND_DESKTOP, NULLHANDLE, 999) == NULLHANDLE);
    P(WinQueryPointer, PMERR_INVALID_HWND, "no such desktop", WinQueryPointer(BAD_HWND) == NULLHANDLE);
    P(WinShowPointer, PMERR_INVALID_HWND, "no such desktop", !WinShowPointer(BAD_HWND, TRUE));
    P(WinQuerySysPointer, PMERR_INVALID_HWND, "no such desktop", WinQuerySysPointer(BAD_HWND, SPTR_ARROW, FALSE) == NULLHANDLE);
    P(WinQuerySysPointer, PMERR_PARAMETER_OUT_OF_RANGE, "no such pointer", WinQuerySysPointer(HWND_DESKTOP, 999, FALSE) == NULLHANDLE);
    P(WinSetPointer, PMERR_INVALID_HWND, "no such desktop", !WinSetPointer(BAD_HWND, WinQuerySysPointer(HWND_DESKTOP, SPTR_ARROW, FALSE)));
    P(WinSetPointer, PMERR_INVALID_HPTR, "no such pointer", !WinSetPointer(HWND_DESKTOP, (HPOINTER)BAD));
    P(WinGetSysBitmap, PMERR_INVALID_HWND, "no such desktop", WinGetSysBitmap(BAD_HWND, SBMP_FILE) == NULLHANDLE);
    P(WinGetSysBitmap, PMERR_PARAMETER_OUT_OF_RANGE, "no such picture", WinGetSysBitmap(HWND_DESKTOP, 999) == NULLHANDLE);
    P(WinGetSysBitmap, PMERR_RESOURCE_NOT_FOUND, "Warpine has none", WinGetSysBitmap(HWND_DESKTOP, SBMP_BTNCORNERS) == NULLHANDLE);
    GpiDeleteBitmap(odd);
}

static void atoms(void)
{
    /* "!" and four bytes name an atom by its number: 0xC123 has no name. */
    static const CHAR by_number[] = { '!', 0x23, (CHAR)0xC1, 0, 0, 0 };
    HATOMTABLE table = WinCreateAtomTable(0, 0);
    ATOM atom = WinAddAtom(table, (PCSZ)"name");
    CHAR text[20];
    needs("an atom", table != NULLHANDLE && atom != 0);

    P(WinAddAtom, PMERR_INVALID_HATOMTBL, "no such table", WinAddAtom(BAD_TABLE, (PCSZ)"name") == 0);
    P(WinAddAtom, PMERR_INVALID_ATOM_NAME, "a long name", WinAddAtom(table, (PCSZ)long_name) == 0);
    P(WinAddAtom, PMERR_INVALID_INTEGER_ATOM, "a number past 0xBFFF", WinAddAtom(table, (PCSZ)"#65535") == 0);
    P(WinAddAtom, PMERR_ATOM_NAME_NOT_FOUND, "nobody's atom", WinAddAtom(table, (PCSZ)by_number) == 0);
    P(WinFindAtom, PMERR_INVALID_HATOMTBL, "no such table", WinFindAtom(BAD_TABLE, (PCSZ)"name") == 0);
    P(WinFindAtom, PMERR_INVALID_ATOM_NAME, "a long name", WinFindAtom(table, (PCSZ)long_name) == 0);
    P(WinFindAtom, PMERR_INVALID_INTEGER_ATOM, "a number past 0xBFFF", WinFindAtom(table, (PCSZ)"#65535") == 0);
    P(WinFindAtom, PMERR_ATOM_NAME_NOT_FOUND, "nobody's name", WinFindAtom(table, (PCSZ)"other") == 0);
    P(WinDeleteAtom, PMERR_INVALID_HATOMTBL, "no such table", WinDeleteAtom(BAD_TABLE, atom) != 0);
    P(WinDeleteAtom, PMERR_INVALID_ATOM, "no such atom", WinDeleteAtom(table, 0xC123) != 0);
    P(WinDeleteAtom, PMERR_INVALID_ATOM, "no atom", WinDeleteAtom(table, 0) == 0);
    P(WinQueryAtomLength, PMERR_INVALID_HATOMTBL, "no such table", WinQueryAtomLength(BAD_TABLE, atom) == 0);
    P(WinQueryAtomLength, PMERR_INVALID_ATOM, "no such atom", WinQueryAtomLength(table, 0xC123) == 0);
    P(WinQueryAtomUsage, PMERR_INVALID_HATOMTBL, "no such table", WinQueryAtomUsage(BAD_TABLE, atom) == 0);
    P(WinQueryAtomUsage, PMERR_INVALID_ATOM, "no such atom", WinQueryAtomUsage(table, 0xC123) == 0);
    P(WinQueryAtomName, PMERR_INVALID_HATOMTBL, "no such table", WinQueryAtomName(BAD_TABLE, atom, (PSZ)text, sizeof text) == 0);
    P(WinQueryAtomName, PMERR_INVALID_ATOM, "no such atom", WinQueryAtomName(table, 0xC123, (PSZ)text, sizeof text) == 0);
    P(WinQueryAtomName, PMERR_INVALID_STRING_PARM, "no memory for it", WinQueryAtomName(table, atom, nothing, 20) == 0);
    P(WinDestroyAtomTable, PMERR_INVALID_HATOMTBL, "no such table", WinDestroyAtomTable(BAD_TABLE) != 0);
    WinDestroyAtomTable(table);
}

static void strings(void)
{
    CHAR text[20];
    PCSZ here = (PCSZ)"text";

    P(WinCompareStrings, PMERR_INVALID_STRING_PARM, "a string that cannot be read", WinCompareStrings(hab, 850, 0, here, NOWHERE, 0) == WCS_ERROR);
    P(WinNextChar, PMERR_INVALID_STRING_PARM, "a string that cannot be read", WinNextChar(hab, 850, 0, NOWHERE) == NOWHERE);
    P(WinPrevChar, PMERR_INVALID_STRING_PARM, "a string that cannot be read", WinPrevChar(hab, 850, 0, NOWHERE, (PCSZ)NOWHERE + 2) != NULL);
    P(WinUpper, PMERR_INVALID_STRING_PARM, "a string that cannot be read", WinUpper(hab, 850, 0, NOWHERE) == 0);
    P(WinUpperChar, PMERR_INV_CODEPAGE, "a code page there is not", WinUpperChar(hab, NO_PAGE, 0, 'a') == 0);
    P(WinCpTranslateChar, PMERR_INVALID_SRC_CODEPAGE, "a code page there is not", WinCpTranslateChar(hab, NO_PAGE, 'a', 850) == 0);
    P(WinCpTranslateChar, PMERR_INVALID_DST_CODEPAGE, "a code page there is not", WinCpTranslateChar(hab, 850, 'a', NO_PAGE) == 0);
    P(WinCpTranslateString, PMERR_INVALID_SRC_CODEPAGE, "a code page there is not", !WinCpTranslateString(hab, NO_PAGE, here, 850, sizeof text, (PSZ)text));
    P(WinCpTranslateString, PMERR_INVALID_DST_CODEPAGE, "a code page there is not", !WinCpTranslateString(hab, 850, here, NO_PAGE, sizeof text, (PSZ)text));
    P(WinCpTranslateString, PMERR_INVALID_STRING_PARM, "a string that cannot be read", !WinCpTranslateString(hab, 850, NOWHERE, 437, sizeof text, (PSZ)text));
    P(WinCpTranslateString, PMERR_PARAMETER_OUT_OF_RANGE, "too little room", !WinCpTranslateString(hab, 850, here, 437, 2, (PSZ)text));
    P(WinLoadString, PMERR_RESOURCE_NOT_FOUND, "no such resource", WinLoadString(hab, NULLHANDLE, 999, sizeof text, (PSZ)text) == 0);
    P(WinLoadString, PMERR_INVALID_PARAMETERS, "no memory for it", WinLoadString(hab, NULLHANDLE, 999, sizeof text, nothing) == 0);
    P(WinLoadMessage, PMERR_RESOURCE_NOT_FOUND, "no such resource", WinLoadMessage(hab, NULLHANDLE, 999, sizeof text, (PSZ)text) == 0);
    P(WinLoadMessage, PMERR_INVALID_PARAMETERS, "no memory for it", WinLoadMessage(hab, NULLHANDLE, 999, sizeof text, nothing) == 0);
}

static void clipboard(void)
{
    needs("the clipboard", WinOpenClipbrd(hab));
    P(WinSetClipbrdData, PMERR_INVALID_FLAG, "no memory model", !WinSetClipbrdData(hab, 1, CF_BITMAP, 0));
    P(WinSetClipbrdData, PMERR_INVALID_INTEGER_ATOM, "a format that is no atom", !WinSetClipbrdData(hab, 1, 0, CFI_HANDLE));
    P(WinSetClipbrdData, PMERR_INV_HBITMAP, "no such bitmap", !WinSetClipbrdData(hab, BAD, CF_BITMAP, CFI_HANDLE));
    P(WinSetClipbrdData, PMERR_INV_HMF, "no such metafile", !WinSetClipbrdData(hab, BAD, CF_METAFILE, CFI_HANDLE));
    P(WinSetClipbrdOwner, PMERR_INVALID_HWND, "no such window", !WinSetClipbrdOwner(hab, BAD_HWND));
    P(WinSetClipbrdViewer, PMERR_INVALID_HWND, "no such window", !WinSetClipbrdViewer(hab, BAD_HWND));
    WinCloseClipbrd(hab);
}

void names(void)
{
    pointers();
    atoms();
    strings();
    clipboard();
}
