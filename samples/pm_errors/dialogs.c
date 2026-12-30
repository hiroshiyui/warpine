/* SPDX-License-Identifier: GPL-3.0-or-later */
/* dialogs.c - the errors of the calls on dialogs, their items, message
 * boxes, menus and the standard dialogs. */
#define INCL_WINSTDDLGS
#include "pm_errors.h"

static void boxes(void)
{
    MB2INFO info = { 0 };
    CHAR room[20];

    P(WinLoadDlg, PMERR_INVALID_HWND, "no such parent", WinLoadDlg(BAD_HWND, NULLHANDLE, WinDefDlgProc, NULLHANDLE, 1, NULL) == NULLHANDLE);
    P(WinLoadDlg, PMERR_INVALID_HWND, "no such owner", WinLoadDlg(HWND_DESKTOP, BAD_HWND, WinDefDlgProc, NULLHANDLE, 1, NULL) == NULLHANDLE);
    P(WinLoadDlg, PMERR_RESOURCE_NOT_FOUND, "no such template", WinLoadDlg(HWND_DESKTOP, frame, WinDefDlgProc, NULLHANDLE, 999, NULL) == NULLHANDLE);
    P(WinDlgBox, PMERR_INVALID_HWND, "no such parent", WinDlgBox(BAD_HWND, frame, WinDefDlgProc, NULLHANDLE, 1, NULL) == (ULONG)DID_ERROR);
    P(WinDlgBox, PMERR_INVALID_PARAMETERS, "no dialog procedure", WinDlgBox(HWND_DESKTOP, frame, NULL, NULLHANDLE, 1, NULL) == (ULONG)DID_ERROR);
    P(WinDlgBox, PMERR_RESOURCE_NOT_FOUND, "no such template", WinDlgBox(HWND_DESKTOP, frame, WinDefDlgProc, NULLHANDLE, 999, NULL) == (ULONG)DID_ERROR);
    P(WinCreateDlg, PMERR_INVALID_HWND, "no such parent", WinCreateDlg(BAD_HWND, frame, WinDefDlgProc, nothing, NULL) == NULLHANDLE);
    P(WinCreateDlg, PMERR_INVALID_PARAMETERS, "no template", WinCreateDlg(HWND_DESKTOP, frame, WinDefDlgProc, NULL, NULL) == NULLHANDLE);
    P(WinSubstituteStrings, PMERR_INVALID_HWND, "no such window", WinSubstituteStrings(BAD_HWND, (PCSZ)"%1", sizeof room, (PSZ)room) == 0);
    P(WinSubstituteStrings, PMERR_INVALID_PARAMETERS, "no room", WinSubstituteStrings(frame, (PCSZ)"%1", 0, (PSZ)room) == 0);
    P(WinSubstituteStrings, PMERR_INVALID_PARAMETERS, "no source", WinSubstituteStrings(frame, NULL, sizeof room, (PSZ)room) == 0);
    P(WinDismissDlg, PMERR_INVALID_HWND, "no such dialog", !WinDismissDlg(BAD_HWND, 1));
    P(WinDismissDlg, PMERR_INVALID_HWND, "no dialog", !WinDismissDlg(WinWindowFromID(frame, FID_TITLEBAR), 1));
    P(WinProcessDlg, PMERR_INVALID_HWND, "no such dialog", WinProcessDlg(BAD_HWND) == DID_CANCEL);

    P(WinMessageBox, PMERR_INVALID_HWND, "no such parent", WinMessageBox(BAD_HWND, frame, (PCSZ)"text", NULL, 0, MB_OK) == (ULONG)MBID_ERROR);
    P(WinMessageBox, PMERR_INVALID_HWND, "no such owner", WinMessageBox(HWND_DESKTOP, BAD_HWND, (PCSZ)"text", NULL, 0, MB_OK) == (ULONG)MBID_ERROR);
    P(WinMessageBox, PMERR_INVALID_FLAG, "buttons PM does not define", WinMessageBox(HWND_DESKTOP, frame, (PCSZ)"text", NULL, 0, 0x000F) == (ULONG)MBID_ERROR);
    info.cb = sizeof info;
    info.cButtons = 1;
    info.flStyle = MB_OK;
    P(WinMessageBox2, PMERR_INVALID_HWND, "no such parent", WinMessageBox2(BAD_HWND, frame, (PCSZ)"text", NULL, 0, &info) == (ULONG)MBID_ERROR);
    P(WinMessageBox2, PMERR_INVALID_HWND, "no such owner", WinMessageBox2(HWND_DESKTOP, BAD_HWND, (PCSZ)"text", NULL, 0, &info) == (ULONG)MBID_ERROR);
    info.flStyle = 0x40000000UL;
    P(WinMessageBox2, PMERR_INVALID_FLAG, "a style PM does not define", WinMessageBox2(HWND_DESKTOP, frame, (PCSZ)"text", NULL, 0, &info) == (ULONG)MBID_ERROR);
}

static void items(void)
{
    POINTL pt = { 1, 1 };
    SHORT number;
    CHAR text[20];

    P(WinEnumDlgItem, PMERR_INVALID_HWND, "no such dialog", WinEnumDlgItem(BAD_HWND, NULLHANDLE, EDI_FIRSTTABITEM) == NULLHANDLE);
    P(WinMapDlgPoints, PMERR_INVALID_HWND, "no such dialog", !WinMapDlgPoints(BAD_HWND, &pt, 1, TRUE));
    P(WinMapDlgPoints, PMERR_INVALID_PARAMETERS, "no memory at the points", !WinMapDlgPoints(frame, nothing, 1, TRUE));
    P(WinQueryDlgItemShort, PMERR_INVALID_HWND, "no such dialog", !WinQueryDlgItemShort(BAD_HWND, 1, &number, TRUE));
    P(WinQueryDlgItemShort, PMERR_INVALID_HWND, "no such item", !WinQueryDlgItemShort(frame, 77, &number, TRUE));
    WinSetDlgItemText(frame, FID_TITLEBAR, (PCSZ)"5");
    P(WinQueryDlgItemShort, PMERR_INVALID_PARAMETERS, "no memory for it", !WinQueryDlgItemShort(frame, FID_TITLEBAR, (PSHORT)nothing, TRUE));
    P(WinSetDlgItemShort, PMERR_INVALID_HWND, "no such dialog", !WinSetDlgItemShort(BAD_HWND, 1, 5, TRUE));
    P(WinSetDlgItemShort, PMERR_INVALID_HWND, "no such item", !WinSetDlgItemShort(frame, 77, 5, TRUE));
    P(WinSetDlgItemText, PMERR_INVALID_HWND, "no such dialog", !WinSetDlgItemText(BAD_HWND, 1, (PCSZ)"text"));
    P(WinSetDlgItemText, PMERR_INVALID_HWND, "no such item", !WinSetDlgItemText(frame, 77, (PCSZ)"text"));
    P(WinQueryDlgItemText, PMERR_INVALID_HWND, "no such dialog", WinQueryDlgItemText(BAD_HWND, 1, sizeof text, (PSZ)text) == 0);
    P(WinQueryDlgItemText, PMERR_INVALID_HWND, "no such item", WinQueryDlgItemText(frame, 77, sizeof text, (PSZ)text) == 0);
    P(WinQueryDlgItemText, PMERR_INVALID_PARAMETERS, "no memory for it", WinQueryDlgItemText(frame, FID_TITLEBAR, 20, nothing) == 0);
    P(WinQueryDlgItemTextLength, PMERR_INVALID_HWND, "no such dialog", WinQueryDlgItemTextLength(BAD_HWND, 1) == 0);
    P(WinQueryDlgItemTextLength, PMERR_INVALID_HWND, "no such item", WinQueryDlgItemTextLength(frame, 77) == 0);
}

static void menus_and_files(void)
{
    static FILEDLG file;
    static FONTDLG font;

    P(WinCreateMenu, PMERR_INVALID_HWND, "no such window", WinCreateMenu(BAD_HWND, NULL) == NULLHANDLE);
    P(WinCreateMenu, PMERR_INVALID_PARAMETERS, "no template there", WinCreateMenu(HWND_OBJECT, NOWHERE) == NULLHANDLE);
    P(WinLoadMenu, PMERR_INVALID_HWND, "no such window", WinLoadMenu(BAD_HWND, NULLHANDLE, 1) == NULLHANDLE);
    P(WinLoadMenu, PMERR_RESOURCE_NOT_FOUND, "no such menu", WinLoadMenu(HWND_OBJECT, NULLHANDLE, 9999) == NULLHANDLE);
    P(WinPopupMenu, PMERR_INVALID_HWND, "no such menu", !WinPopupMenu(client, client, BAD_HWND, 0, 0, 0, 0));
    file.cbSize = sizeof file;
    file.fl = FDS_OPEN_DIALOG;
    P(WinFileDlg, PMERR_INVALID_HWND, "no such parent", WinFileDlg(BAD_HWND, frame, &file) == NULLHANDLE);
    P(WinFileDlg, PMERR_INVALID_PARAMETERS, "no structure", WinFileDlg(HWND_DESKTOP, frame, NULL) == NULLHANDLE);
    font.cbSize = sizeof font;
    P(WinFontDlg, PMERR_INVALID_HWND, "no such parent", WinFontDlg(BAD_HWND, frame, &font) == NULLHANDLE);
    P(WinFontDlg, PMERR_INVALID_PARAMETERS, "no structure", WinFontDlg(HWND_DESKTOP, frame, NULL) == NULLHANDLE);
}

void dialogs(void)
{
    boxes();
    items();
    menus_and_files();
}
