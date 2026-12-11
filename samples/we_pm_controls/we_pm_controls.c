/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_pm_controls - dialogs, menus and controls in a WE PM program
 * (ADR-0188 addendum): the frame's menu from the program's resources
 * (MM_QUERYITEM into a MENUITEM), WinQueryClassInfo giving the 64-bit
 * window procedure back, a pointer above 4 GB kept with WinSetWindowPtr,
 * a menu command reaching the 64-bit client, a modal dialog run by
 * WinDlgBox from inside that window procedure with a 64-bit dialog
 * procedure (WM_INITDLG's creation parameters, list box items, LN_SELECT
 * through WM_CONTROL, an owner-drawn list box's WM_MEASUREITEM and
 * WM_DRAWITEM with its OWNERITEM, a timer, BM_CLICK's WM_COMMAND,
 * WinDismissDlg's result), then WM_CLOSE ending the loop. Each check
 * prints an ok / FAIL line through DosWrite, then "done N/M". */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#include <os2.h>
#include <string.h>
#include "we_pm_controls.h"

#define TIMER_ID 1
#define DLG_RESULT 42

static int passed, total;
static int command_seen, initdlg_ok, select_seen, measured, drawn, draw_ok;
static ULONG dlg_result;
static char cookie[] = "creation parameters";

static void say(const char *s)
{
    ULONG n;
    DosWrite(1, (PVOID)s, strlen(s), &n);
}

static void check(const char *what, int ok)
{
    total++;
    if (ok) passed++;
    say("we_pm_controls: ");
    say(what);
    say(ok ? ": ok\n" : ": FAIL\n");
}

static MRESULT EXPENTRY dlg_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    switch (msg) {
    case WM_INITDLG: {
        static const char *items[] = { "one", "two", "three" };
        int i;
        initdlg_ok = PVOIDFROMMP(mp2) == cookie;
        for (i = 0; i < 3; i++) {
            WinSendDlgItemMsg(hwnd, ID_LIST, LM_INSERTITEM, MPFROMSHORT(LIT_END), MPFROMP(items[i]));
            WinSendDlgItemMsg(hwnd, ID_OWNER, LM_INSERTITEM, MPFROMSHORT(LIT_END), MPFROMP(items[i]));
        }
        WinSendDlgItemMsg(hwnd, ID_LIST, LM_SELECTITEM, MPFROMSHORT(1), MPFROMSHORT(TRUE));
        /* Dismissed once the owner-drawn items have been painted. */
        WinStartTimer(WinQueryAnchorBlock(hwnd), hwnd, TIMER_ID, 300);
        return 0;
    }
    case WM_CONTROL:
        if (SHORT1FROMMP(mp1) == ID_LIST && SHORT2FROMMP(mp1) == LN_SELECT)
            select_seen++;
        return 0;
    case WM_MEASUREITEM:
        if (SHORT1FROMMP(mp1) == ID_OWNER) {
            measured++;
            return MRFROMSHORT(14);
        }
        break;
    case WM_DRAWITEM:
        if (SHORT1FROMMP(mp1) == ID_OWNER) {
            POWNERITEM oi = (POWNERITEM)PVOIDFROMMP(mp2);
            char text[16];
            SHORT n = SHORT1FROMMR(WinSendMsg(oi->hwnd, LM_QUERYITEMTEXT,
                                              MPFROM2SHORT(oi->idItem, sizeof text), MPFROMP(text)));
            POINTL at = { oi->rclItem.xLeft + 2, oi->rclItem.yBottom + 2 };
            drawn++;
            draw_ok += oi->hps != NULLHANDLE && oi->idItem >= 0 && oi->idItem < 3 && n > 0
                       && oi->rclItem.xRight > oi->rclItem.xLeft;
            if (n > 0) GpiCharStringAt(oi->hps, &at, n, text);
            return MRFROMLONG(TRUE);
        }
        break;
    case WM_TIMER:
        if (SHORT1FROMMP(mp1) == TIMER_ID) {
            WinStopTimer(WinQueryAnchorBlock(hwnd), hwnd, TIMER_ID);
            WinSendDlgItemMsg(hwnd, DID_OK, BM_CLICK, MPFROMSHORT(TRUE), 0);
            return 0;
        }
        break;
    case WM_COMMAND:
        if (SHORT1FROMMP(mp1) == DID_OK) {
            char text[16] = "";
            SHORT sel = SHORT1FROMMR(WinSendDlgItemMsg(hwnd, ID_LIST, LM_QUERYSELECTION, MPFROMSHORT(LIT_FIRST), 0));
            WinSendDlgItemMsg(hwnd, ID_LIST, LM_QUERYITEMTEXT, MPFROM2SHORT(sel, sizeof text), MPFROMP(text));
            WinDismissDlg(hwnd, strcmp(text, "two") == 0 ? DLG_RESULT : 1);
            return 0;
        }
        break;
    }
    return WinDefDlgProc(hwnd, msg, mp1, mp2);
}

static MRESULT EXPENTRY client_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    switch (msg) {
    case WM_COMMAND:
        if (SHORT1FROMMP(mp1) == IDM_HELLO && SHORT1FROMMP(mp2) == CMDSRC_MENU) {
            command_seen++;
            /* A modal dialog run from inside a window procedure. */
            dlg_result = WinDlgBox(HWND_DESKTOP, hwnd, dlg_proc, NULLHANDLE, ID_DLG, cookie);
            WinPostMsg(WinQueryWindow(hwnd, QW_PARENT), WM_CLOSE, 0, 0);
        }
        return 0;
    case WM_PAINT: {
        RECTL r;
        HPS hps = WinBeginPaint(hwnd, NULLHANDLE, &r);
        WinFillRect(hps, &r, CLR_WHITE);
        WinEndPaint(hps);
        return 0;
    }
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

int main(void)
{
    HAB hab = WinInitialize(0);
    HMQ hmq = WinCreateMsgQueue(hab, 0);
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MENU;
    HWND client = NULLHANDLE, frame, menu;
    CLASSINFO ci;
    MENUITEM mi;
    QMSG qmsg;
    PVOID high = NULL;

    check("WinRegisterClass", WinRegisterClass(hab, "WeControls", client_proc, CS_SIZEREDRAW, sizeof(ULONG)));
    memset(&ci, 0xA5, sizeof ci);
    check("WinQueryClassInfo gives the 64-bit window procedure back",
          WinQueryClassInfo(hab, "WeControls", &ci) && ci.pfnWindowProc == client_proc
          && (ci.flClassStyle & CS_SIZEREDRAW) && ci.cbWindowData == sizeof(ULONG));
    frame = WinCreateStdWindow(HWND_DESKTOP, WS_VISIBLE, &flags, "WeControls", "WE controls", 0,
                               NULLHANDLE, ID_MAIN, &client);
    menu = WinWindowFromID(frame, FID_MENU);
    check("WinCreateStdWindow with the program's menu", frame != NULLHANDLE && client != NULLHANDLE && menu != NULLHANDLE);
    memset(&mi, 0, sizeof mi);
    check("MM_QUERYITEM fills a MENUITEM",
          WinSendMsg(menu, MM_QUERYITEM, MPFROM2SHORT(IDM_HELLO, TRUE), MPFROMP(&mi)) && mi.id == IDM_HELLO
          && SHORT1FROMMR(WinSendMsg(menu, MM_QUERYITEMCOUNT, 0, 0)) == 1);
    check("DosAllocMem(OBJ_ANY) above 4 GB",
          DosAllocMem(&high, 4096, PAG_READ | PAG_WRITE | PAG_COMMIT | OBJ_ANY) == 0 && (ULONG_PTR)high > 0xFFFFFFFFUL);
    check("WinSetWindowPtr / WinQueryWindowPtr keep a pointer above 4 GB",
          WinSetWindowPtr(client, QWL_USER, high) && WinQueryWindowPtr(client, QWL_USER) == high);
    /* As a menu choice posts it (pm_menubar.rs). */
    WinPostMsg(client, WM_COMMAND, MPFROMSHORT(IDM_HELLO), MPFROM2SHORT(CMDSRC_MENU, FALSE));
    while (WinGetMsg(hab, &qmsg, NULLHANDLE, 0, 0)) WinDispatchMsg(hab, &qmsg);
    check("the menu command reaches the client", command_seen == 1);
    check("WM_INITDLG carries WinDlgBox's creation parameters", initdlg_ok);
    check("LN_SELECT through WM_CONTROL", select_seen >= 1);
    check("WM_MEASUREITEM for the owner-drawn list box", measured >= 1);
    check("WM_DRAWITEM with an OWNERITEM", drawn >= 1 && draw_ok == drawn);
    check("BM_CLICK, WM_COMMAND and WinDismissDlg's result from WinDlgBox", dlg_result == DLG_RESULT);
    check("WM_CLOSE ends the loop, WinDestroyWindow", WinDestroyWindow(frame));
    DosFreeMem(high);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    {
        char line[48] = "we_pm_controls: done ";
        char *p = line + strlen(line);
        *p++ = (char)('0' + passed / 10); *p++ = (char)('0' + passed % 10); *p++ = '/';
        *p++ = (char)('0' + total / 10); *p++ = (char)('0' + total % 10); *p++ = '\n'; *p = 0;
        say(line);
    }
    return passed == total ? 0 : 1;
}
