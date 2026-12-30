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
 * WinDismissDlg's result), then WM_CLOSE ending the loop. Message
 * parameters of 64 bits (ADR-0188 addendum 2): sent and posted to the
 * program's own window whole, an MRESULT past 32 bits, list box text
 * above 4 GB lowered for the built-in control, WinDlgBox's creation
 * parameters above 4 GB, and a broadcast to the desktop carrying them
 * (protocol 30, ADR-0188 addendum 10). Each check prints
 * an ok / FAIL line through DosWrite, then "done N/M". */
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
/* Memory above 4 GB (DosAllocMem with OBJ_ANY): the dialog's creation
 * parameters, list box text and a buffer. */
static char *high;
#define COOKIE (high + 256)
#define HIGH_TEXT (high + 512)
#define HIGH_BUF (high + 1024)
#define WIDE_VALUE 0x123456789ABCDEF0ULL
static int sent_wide_ok, high_text_ok;
/* An item's handle is pointer-sized (ADR-0214): a pointer into the pool's
 * window, one into the reservation area (where the host gives one) and a
 * value that is no address, each kept as given. */
static ULONG_PTR handles[3];
static int handles_ok, handle_draws, draw_handle_ok, combo_ok, posted_handle_ok;
static MPARAM posted_mp1, posted_mp2;
/* ADR-0188 addendum 5: whole MPARAMs to another thread's window and
 * through a broadcast within the program. */
static volatile HWND other_hwnd;
static int other_ok, broadcast_ok;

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

/* A subclass that passes everything on to the list box's own procedure. */
static PFNWP list_proc;
static int subclass_calls, subclass_ok, broadcast_ok;

static MRESULT EXPENTRY list_subclass(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    subclass_calls++;
    return list_proc(hwnd, msg, mp1, mp2);
}

static MRESULT EXPENTRY dlg_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    switch (msg) {
    case WM_INITDLG: {
        static const char *items[] = { "one", "two", "three" };
        int i;
        initdlg_ok = PVOIDFROMMP(mp2) == COOKIE;
        for (i = 0; i < 3; i++) {
            WinSendDlgItemMsg(hwnd, ID_LIST, LM_INSERTITEM, MPFROMSHORT(LIT_END), MPFROMP(items[i]));
            WinSendDlgItemMsg(hwnd, ID_OWNER, LM_INSERTITEM, MPFROMSHORT(LIT_END), MPFROMP(items[i]));
        }
        /* Text above 4 GB, given to the built-in list box and read back
         * into memory above 4 GB. */
        strcpy(HIGH_TEXT, "above");
        WinSendDlgItemMsg(hwnd, ID_LIST, LM_INSERTITEM, MPFROMSHORT(LIT_END), MPFROMP(HIGH_TEXT));
        high_text_ok = SHORT1FROMMR(WinSendDlgItemMsg(hwnd, ID_LIST, LM_QUERYITEMTEXT, MPFROM2SHORT(3, 16), MPFROMP(HIGH_BUF))) == 5
                       && strcmp(HIGH_BUF, "above") == 0;
        WinSendDlgItemMsg(hwnd, ID_LIST, LM_SELECTITEM, MPFROMSHORT(1), MPFROMSHORT(TRUE));
        handles_ok = 1;
        for (i = 0; i < 3; i++) {
            handles_ok = handles_ok
                && WinSendDlgItemMsg(hwnd, ID_OWNER, LM_SETITEMHANDLE, MPFROMSHORT(i), (MPARAM)handles[i])
                && (ULONG_PTR)WinSendDlgItemMsg(hwnd, ID_OWNER, LM_QUERYITEMHANDLE, MPFROMSHORT(i), 0) == handles[i];
        }
        /* Through WinSendMsg too, and an item never given one has none. */
        handles_ok = handles_ok
            && (ULONG_PTR)WinSendMsg(WinWindowFromID(hwnd, ID_OWNER), LM_QUERYITEMHANDLE, MPFROMSHORT(1), 0) == handles[1]
            && WinSendDlgItemMsg(hwnd, ID_LIST, LM_QUERYITEMHANDLE, MPFROMSHORT(0), 0) == 0;
        /* A subclassed list keeps a handle as any does, and one of 32
         * bits that reads as an address of Warpine's comes back as set. */
        {
            HWND list = WinWindowFromID(hwnd, ID_LIST);
            ULONG_PTR low = 0x40001000UL;
            list_proc = WinSubclassWindow(list, list_subclass);
            subclass_ok = list_proc != NULL;
            for (i = 0; i < 3 && subclass_ok; i++) {
                subclass_ok = WinSendMsg(list, LM_SETITEMHANDLE, MPFROMSHORT(i), (MPARAM)handles[i])
                    && (ULONG_PTR)WinSendMsg(list, LM_QUERYITEMHANDLE, MPFROMSHORT(i), 0) == handles[i];
            }
            subclass_ok = subclass_ok && subclass_calls >= 6
                && WinSendMsg(list, LM_SETITEMHANDLE, MPFROMSHORT(3), (MPARAM)low)
                && (ULONG_PTR)WinSendMsg(list, LM_QUERYITEMHANDLE, MPFROMSHORT(3), 0) == low;
            if (list_proc) WinSubclassWindow(list, list_proc);
            subclass_ok = subclass_ok
                && (ULONG_PTR)WinSendMsg(list, LM_QUERYITEMHANDLE, MPFROMSHORT(3), 0) == low
                && (ULONG_PTR)WinSendMsg(list, LM_QUERYITEMHANDLE, MPFROMSHORT(2), 0) == handles[2];
            /* A broadcast reaches the list as a send does (round forty). */
            broadcast_ok = 1;
            for (i = 0; i < 3; i++) {
                broadcast_ok = broadcast_ok
                    && WinBroadcastMsg(hwnd, LM_SETITEMHANDLE, MPFROMSHORT(3), (MPARAM)handles[i], BMSG_SEND)
                    && (ULONG_PTR)WinSendMsg(list, LM_QUERYITEMHANDLE, MPFROMSHORT(3), 0) == handles[i];
            }
        }
        /* A combination box hands a handle on to its list. */
        {
            HWND combo = WinCreateWindow(hwnd, WC_COMBOBOX, (PCSZ)"", CBS_SIMPLE, 0, 0, 60, 60,
                                         hwnd, HWND_BOTTOM, ID_COMBO, NULL, NULL);
            combo_ok = combo != NULLHANDLE;
            for (i = 0; i < 3 && combo_ok; i++) {
                combo_ok = SHORT1FROMMR(WinSendMsg(combo, LM_INSERTITEM, MPFROMSHORT(LIT_END), MPFROMP(items[i]))) == i
                    && WinSendMsg(combo, LM_SETITEMHANDLE, MPFROMSHORT(i), (MPARAM)handles[i])
                    && (ULONG_PTR)WinSendMsg(combo, LM_QUERYITEMHANDLE, MPFROMSHORT(i), 0) == handles[i];
            }
        }
        /* Posted: set when the dialog's loop dispatches it, by WM_TIMER. */
        WinPostMsg(WinWindowFromID(hwnd, ID_LIST), LM_SETITEMHANDLE, MPFROMSHORT(0), (MPARAM)handles[1]);
        WinInvalidateRect(WinWindowFromID(hwnd, ID_OWNER), NULL, FALSE);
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
            /* An item drawn as it is inserted has no handle yet. */
            if (handles_ok) {
                handle_draws++;
                draw_handle_ok += oi->idItem >= 0 && oi->idItem < 3 && oi->hItem == handles[oi->idItem];
            }
            if (n > 0) GpiCharStringAt(oi->hps, &at, n, text);
            return MRFROMLONG(TRUE);
        }
        break;
    case WM_TIMER:
        if (SHORT1FROMMP(mp1) == TIMER_ID) {
            WinStopTimer(WinQueryAnchorBlock(hwnd), hwnd, TIMER_ID);
            posted_handle_ok = (ULONG_PTR)WinSendDlgItemMsg(hwnd, ID_LIST, LM_QUERYITEMHANDLE, MPFROMSHORT(0), 0) == handles[1];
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
            dlg_result = WinDlgBox(HWND_DESKTOP, hwnd, dlg_proc, NULLHANDLE, ID_DLG, COOKIE);
            WinPostMsg(WinQueryWindow(hwnd, QW_PARENT), WM_CLOSE, 0, 0);
        }
        return 0;
    case WM_USER + 1:
        /* Sent: a 64-bit integer and a pointer above 4 GB, whole. */
        sent_wide_ok = (ULONG_PTR)mp1 == WIDE_VALUE && PVOIDFROMMP(mp2) == high;
        return MRFROMP(high + 1);
    case WM_USER + 2:
        posted_mp1 = mp1;
        posted_mp2 = mp2;
        return 0;
    case WM_USER + 4:
        /* Broadcast within the program: whole. */
        broadcast_ok = (ULONG_PTR)mp1 == WIDE_VALUE && PVOIDFROMMP(mp2) == high;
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

/* The second thread's window: a pointer above 4 GB from the first thread
 * arrives whole and reads through; its MRESULT, past 32 bits, goes back
 * whole (round seven W2). */
static MRESULT EXPENTRY other_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_USER + 5) {
        other_ok = (ULONG_PTR)mp1 == WIDE_VALUE && PVOIDFROMMP(mp2) == high
                   && strcmp((const char *)PVOIDFROMMP(mp2), "high") == 0;
        return (MRESULT)(high + 2);
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

static void APIENTRY other_thread(ULONG_PTR unused)
{
    HAB hab = WinInitialize(0);
    HMQ hmq = WinCreateMsgQueue(hab, 0);
    QMSG qmsg;
    HWND hwnd;
    (void)unused;
    WinRegisterClass(hab, "WeOther", other_proc, 0, 0);
    hwnd = WinCreateWindow(HWND_OBJECT, "WeOther", "", 0, 0, 0, 0, 0, NULLHANDLE, HWND_TOP, 1, NULL, NULL);
    other_hwnd = hwnd;
    while (WinGetMsg(hab, &qmsg, NULLHANDLE, 0, 0)) WinDispatchMsg(hab, &qmsg);
    WinDestroyWindow(hwnd);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
}

int main(void)
{
    HAB hab = WinInitialize(0);
    HMQ hmq = WinCreateMsgQueue(hab, 0);
    ULONG flags = FCF_TITLEBAR | FCF_SHELLPOSITION | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MENU;
    HWND client = NULLHANDLE, frame, menu;
    CLASSINFO ci;
    MENUITEM mi;
    QMSG qmsg;
    PVOID mem = NULL;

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
    /* A menu item's handle is pointer-sized (ADR-0214): a MENUITEM of 20
     * bytes here, the handle a value of 64 bits, whole both ways. */
    memset(&mi, 0, sizeof mi);
    check("MM_SETITEMHANDLE keeps a value of 64 bits, MM_QUERYITEM gives it whole",
          sizeof mi == 20 && WinSendMsg(menu, MM_SETITEMHANDLE, MPFROMSHORT(IDM_HELLO), (MPARAM)WIDE_VALUE)
          && WinSendMsg(menu, MM_QUERYITEM, MPFROM2SHORT(IDM_HELLO, TRUE), MPFROMP(&mi)) && mi.hItem == WIDE_VALUE
          && mi.id == IDM_HELLO);
    check("DosAllocMem(OBJ_ANY) above 4 GB",
          DosAllocMem(&mem, 4096, PAG_READ | PAG_WRITE | PAG_COMMIT | OBJ_ANY) == 0 && (ULONG_PTR)mem > 0xFFFFFFFFUL);
    high = mem;
    {
        PVOID far = 0;
        handles[0] = (ULONG_PTR)(high + 2048);
        handles[1] = DosAllocMem(&far, 4096, PAG_READ | PAG_WRITE | PAG_COMMIT | WRP_OBJ_AREA) == 0 ? (ULONG_PTR)far : WIDE_VALUE + 1;
        handles[2] = WIDE_VALUE;
    }
    check("WinSetWindowPtr / WinQueryWindowPtr keep a pointer above 4 GB",
          WinSetWindowPtr(client, QWL_USER, high) && WinQueryWindowPtr(client, QWL_USER) == high);
    check("WinSendMsg: MPARAMs and the MRESULT past 32 bits, whole",
          WinSendMsg(client, WM_USER + 1, (MPARAM)WIDE_VALUE, MPFROMP(high)) == (MRESULT)(high + 1) && sent_wide_ok);
    check("WinBroadcastMsg carries an MPARAM past 32 bits to other programs (protocol 30)",
          WinBroadcastMsg(HWND_DESKTOP, WM_USER + 3, (MPARAM)WIDE_VALUE, 0, BMSG_POST));
    check("WinBroadcastMsg within the program: MPARAMs past 32 bits, whole",
          WinBroadcastMsg(frame, WM_USER + 4, (MPARAM)WIDE_VALUE, MPFROMP(high), BMSG_SEND | BMSG_DESCENDANTS)
          && broadcast_ok);
    {
        TID tid;
        int waited = 0;
        strcpy(high, "high");
        if (DosCreateThread(&tid, other_thread, 0, 0, 65536) == 0) {
            while (!other_hwnd && waited++ < 500) DosSleep(10);
            MRESULT back = other_hwnd ? WinSendMsg(other_hwnd, WM_USER + 5, (MPARAM)WIDE_VALUE, MPFROMP(high)) : 0;
            check("WinSendMsg to another thread's window: MPARAMs past 32 bits, whole", other_hwnd && other_ok);
            check("  and its MRESULT past 32 bits, whole", back == (MRESULT)(high + 2));
            if (other_hwnd) WinPostMsg(other_hwnd, WM_QUIT, 0, 0);
            DosWaitThread(&tid, DCWW_WAIT);
        } else {
            check("WinSendMsg to another thread's window: a thread", 0);
        }
    }
    WinPostMsg(client, WM_USER + 2, (MPARAM)WIDE_VALUE, MPFROMP(high));
    /* As a menu choice posts it (pm_menubar.rs). */
    WinPostMsg(client, WM_COMMAND, MPFROMSHORT(IDM_HELLO), MPFROM2SHORT(CMDSRC_MENU, FALSE));
    while (WinGetMsg(hab, &qmsg, NULLHANDLE, 0, 0)) WinDispatchMsg(hab, &qmsg);
    check("WinPostMsg: MPARAMs past 32 bits through the QMSG, whole",
          (ULONG_PTR)posted_mp1 == WIDE_VALUE && PVOIDFROMMP(posted_mp2) == high);
    check("the menu command reaches the client", command_seen == 1);
    check("WM_INITDLG carries WinDlgBox's creation parameters above 4 GB", initdlg_ok);
    check("list box text above 4 GB, in and out", high_text_ok);
    check("LN_SELECT through WM_CONTROL", select_seen >= 1);
    check("WM_MEASUREITEM for the owner-drawn list box", measured >= 1);
    check("WM_DRAWITEM with an OWNERITEM", drawn >= 1 && draw_ok == drawn);
    check("LM_SETITEMHANDLE keeps a pointer past 4 GB, LM_QUERYITEMHANDLE gives it whole", handles_ok);
    check("... and set by WinBroadcastMsg", broadcast_ok);
    check("OWNERITEM.hItem is the item's handle, whole", handle_draws >= 1 && draw_handle_ok == handle_draws);
    check("a subclassed list keeps handles whole, and one that reads as a pool address as set", subclass_ok);
    check("a combination box's items keep handles whole", combo_ok);
    check("a posted LM_SETITEMHANDLE sets the handle whole", posted_handle_ok);
    check("BM_CLICK, WM_COMMAND and WinDismissDlg's result from WinDlgBox", dlg_result == DLG_RESULT);
    check("WM_CLOSE ends the loop, WinDestroyWindow", WinDestroyWindow(frame));
    DosFreeMem(mem);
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
