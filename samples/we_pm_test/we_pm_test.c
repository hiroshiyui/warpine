/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_pm_test - a WE PM program (ADR-0188): a frame and a client window
 * whose window procedure is 64-bit code, called back by Warpine with
 * System V arguments. WM_CREATE from WinCreateStdWindow, WinSendMsg with
 * its MPARAMs and MRESULT, a posted message, WM_PAINT drawing with GPI,
 * the message loop with the 64-bit QMSG, WM_DESTROY from
 * WinDestroyWindow. Each check prints an ok / FAIL line through DosWrite,
 * then "done N/M". */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#include <os2.h>
#include <string.h>

static int passed, total;
static int created, user_seen, posted_seen, painted, destroyed;

static void say(const char *s)
{
    ULONG n;
    DosWrite(1, (PVOID)s, strlen(s), &n);
}

static void check(const char *what, int ok)
{
    total++;
    if (ok) passed++;
    say("we_pm_test: ");
    say(what);
    say(ok ? ": ok\n" : ": FAIL\n");
}

static MRESULT EXPENTRY client_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    switch (msg) {
    case WM_CREATE:
        created++;
        return 0;
    case WM_USER + 1:
        user_seen = LONGFROMMP(mp1) == 0x1234 && LONGFROMMP(mp2) == 0x5678;
        WinPostMsg(hwnd, WM_USER + 2, MPFROMLONG(7), 0);
        return MRFROMLONG(0xABCD);
    case WM_USER + 2:
        posted_seen += LONGFROMMP(mp1) == 7;
        return 0;
    case WM_PAINT: {
        RECTL r;
        POINTL at = { 10, 10 };
        HPS hps = WinBeginPaint(hwnd, NULLHANDLE, &r);
        GpiCharStringAt(hps, &at, 11, "WE PM hello");
        WinEndPaint(hps);
        painted++;
        /* Drawn: the loop may end. */
        WinPostMsg(hwnd, WM_QUIT, 0, 0);
        return 0;
    }
    case WM_DESTROY:
        destroyed++;
        break;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

int main(void)
{
    HAB hab = WinInitialize(0);
    HMQ hmq = WinCreateMsgQueue(hab, 0);
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER;
    HWND client = NULLHANDLE, frame;
    QMSG qmsg;
    MRESULT r;

    check("QMSG is 40 bytes", sizeof(QMSG) == 40);
    check("WinInitialize / WinCreateMsgQueue", hab != NULLHANDLE && hmq != NULLHANDLE);
    check("WinRegisterClass with a 64-bit window procedure", WinRegisterClass(hab, "WeClient", client_proc, CS_SIZEREDRAW, 0));
    frame = WinCreateStdWindow(HWND_DESKTOP, WS_VISIBLE, &flags, "WeClient", "WE PM", 0, NULLHANDLE, 0, &client);
    check("WinCreateStdWindow calls WM_CREATE", frame != NULLHANDLE && client != NULLHANDLE && created == 1);
    r = WinSendMsg(client, WM_USER + 1, MPFROMLONG(0x1234), MPFROMLONG(0x5678));
    check("WinSendMsg: MPARAMs in, the MRESULT back", LONGFROMMR(r) == 0xABCD && user_seen);
    while (WinGetMsg(hab, &qmsg, NULLHANDLE, 0, 0)) WinDispatchMsg(hab, &qmsg);
    check("the posted message through WinGetMsg / WinDispatchMsg", posted_seen == 1);
    check("WM_PAINT drew with GPI", painted >= 1);
    check("WinDestroyWindow calls WM_DESTROY", WinDestroyWindow(frame) && destroyed >= 1);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    {
        char line[48] = "we_pm_test: done ";
        char *p = line + strlen(line);
        *p++ = (char)('0' + passed / 10); *p++ = (char)('0' + passed % 10); *p++ = '/';
        *p++ = (char)('0' + total / 10); *p++ = (char)('0' + total % 10); *p++ = '\n'; *p = 0;
        say(line);
    }
    return passed == total ? 0 : 1;
}
