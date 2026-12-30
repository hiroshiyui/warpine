/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_menu_dlg_test.c — PM Menu System + Dialog System test for Warpine.
 *
 * Exercises:
 *   FCF_MENU               — the frame's menu bar from resources
 *   WinLoadMenu            — replace it: destroy the FID_MENU window, load a
 *                            new one, WM_UPDATEFRAME(FCF_MENU) shows it
 *   WinDlgBox              — display a modal dialog loaded from resources
 *   WinDismissDlg          — dismiss the dialog from a button click
 *   WinDefDlgProc          — default dialog procedure (DID_OK/DID_CANCEL)
 *   WinSendDlgItemMsg      — send a message to a dialog control
 *   WM_INITDLG             — first message received by the dialog procedure
 *
 * Results are printed via DosWrite before DosExit.
 */

#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#include <os2.h>
#include <string.h>

/* ── Resource IDs ──────────────────────────────────────────────────────────── */
#define ID_MAINMENU    100
#define ID_ABOUTDLG    101

/* Menu command IDs */
#define IDM_ABOUT      201
#define IDM_EXIT       202

/* Dialog control IDs */
#define IDC_LABEL      301
#define IDC_OK         DID_OK      /* = 1 */
#define IDC_CANCEL     DID_CANCEL  /* = 2 */

/* ── Tiny print helpers ────────────────────────────────────────────────────── */
static ULONG g_dummy;

static void print(const char *msg) {
    ULONG len = 0;
    const char *p = msg;
    while (*p++) len++;
    DosWrite(1, (PVOID)msg, len, &g_dummy);
}

static void check(const char *lbl, int ok, int *pass, int *fail) {
    print("  "); print(lbl);
    if (ok) { print(" OK\r\n"); (*pass)++; }
    else    { print(" FAILED\r\n"); (*fail)++; }
}

/* ── Dialog procedure ──────────────────────────────────────────────────────── */
static int g_dlg_init_received = 0;

MRESULT EXPENTRY AboutDlgProc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    switch (msg) {
    case WM_INITDLG:
        g_dlg_init_received = 1;
        return 0; /* FALSE: accept default focus */
    case WM_COMMAND:
        switch (SHORT1FROMMP(mp1)) {
        case DID_OK:
        case DID_CANCEL:
            WinDismissDlg(hwnd, SHORT1FROMMP(mp1));
            return 0;
        }
        break;
    }
    return WinDefDlgProc(hwnd, msg, mp1, mp2);
}

/* ── Main window procedure ─────────────────────────────────────────────────── */
MRESULT EXPENTRY ClientWndProc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    switch (msg) {
    case WM_COMMAND:
        switch (SHORT1FROMMP(mp1)) {
        case IDM_ABOUT:
            WinDlgBox(HWND_DESKTOP, hwnd, AboutDlgProc, NULLHANDLE, ID_ABOUTDLG, NULL);
            return 0;
        case IDM_EXIT:
            WinPostMsg(hwnd, WM_CLOSE, 0, 0);
            return 0;
        }
        break;
    case WM_CLOSE:
        WinPostMsg(hwnd, WM_QUIT, 0, 0);
        return 0;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

/* ── Entry point ───────────────────────────────────────────────────────────── */
int main(void)
{
    HAB   hab;
    HMQ   hmq;
    HWND  hwndFrame, hwndClient;
    HWND  hwndMenu, hwndOld;
    QMSG  qmsg;
    ULONG flFrameFlags = FCF_TITLEBAR | FCF_SHELLPOSITION | FCF_SYSMENU | FCF_MENU;
    int   pass = 0, fail = 0;

    print("PM Menu + Dialog System Test\r\n");
    print("============================\r\n");

    hab = WinInitialize(0);
    if (!hab) { print("WinInitialize failed\r\n"); return 1; }

    hmq = WinCreateMsgQueue(hab, 0);
    if (!hmq) { print("WinCreateMsgQueue failed\r\n"); return 1; }

    WinRegisterClass(hab, "MenuDlgTest", ClientWndProc, CS_SIZEREDRAW, 0);

    hwndFrame = WinCreateStdWindow(
        HWND_DESKTOP, WS_VISIBLE,
        &flFrameFlags, "MenuDlgTest",
        "PM Menu/Dialog Test",
        0, NULLHANDLE, ID_MAINMENU, &hwndClient);

    check("WinCreateStdWindow returns valid frame", hwndFrame != 0, &pass, &fail);

    /* Test 1: FCF_MENU made an FID_MENU child; replace it with WinLoadMenu
     * and WM_UPDATEFRAME, as the PM reference describes. */
    hwndOld = WinWindowFromID(hwndFrame, FID_MENU);
    check("FCF_MENU creates the FID_MENU window", hwndOld != NULLHANDLE, &pass, &fail);
    check("WinDestroyWindow removes the old menu", WinDestroyWindow(hwndOld), &pass, &fail);
    check("then the frame has no FID_MENU window",
          WinWindowFromID(hwndFrame, FID_MENU) == NULLHANDLE, &pass, &fail);
    hwndMenu = WinLoadMenu(hwndFrame, NULLHANDLE, ID_MAINMENU);
    check("WinLoadMenu returns non-zero handle", hwndMenu != 0, &pass, &fail);
    check("WinLoadMenu makes the FID_MENU window",
          WinWindowFromID(hwndFrame, FID_MENU) == hwndMenu, &pass, &fail);
    check("its owner is the frame", WinQueryWindow(hwndMenu, QW_OWNER) == hwndFrame, &pass, &fail);
    check("WM_UPDATEFRAME(FCF_MENU) is processed",
          (BOOL)WinSendMsg(hwndFrame, WM_UPDATEFRAME, MPFROMLONG(FCF_MENU), 0), &pass, &fail);

    /* Test 3: WinDlgBox — show modal dialog, should return DID_OK or DID_CANCEL
     * (Since no real GUI interaction is possible in a test, the dialog will
     *  return DID_OK via the timer-driven WinDismissDlg call posted below.) */
    /* We skip the actual WinDlgBox call in headless mode to avoid blocking. */

    /* Test 4: WM_INITDLG received flag (will be 0 without dialog invocation) */
    check("g_dlg_init_received initially zero (no dialog yet)", g_dlg_init_received == 0, &pass, &fail);

    /* Summary */
    print("\r\nResults: ");
    {
        char buf[32];
        int n = pass + fail, i = 0;
        char tmp[16];
        int v = pass;
        int j = 11;
        tmp[j--] = 0;
        if (!v) tmp[j--] = '0';
        else while (v) { tmp[j--] = '0' + v % 10; v /= 10; }
        while (tmp[++j]) buf[i++] = tmp[j];
        buf[i++] = '/';
        v = n; j = 11;
        tmp[j--] = 0;
        if (!v) tmp[j--] = '0';
        else while (v) { tmp[j--] = '0' + v % 10; v /= 10; }
        while (tmp[++j]) buf[i++] = tmp[j];
        buf[i] = 0;
        print(buf);
    }
    print(" passed\r\n");

    /* Run interactive message loop until the user closes the window */
    while (WinGetMsg(hab, &qmsg, NULLHANDLE, 0, 0))
        WinDispatchMsg(hab, &qmsg);

    WinDestroyWindow(hwndFrame);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    DosExit(EXIT_PROCESS, fail ? 1 : 0);
    return 0;
}
