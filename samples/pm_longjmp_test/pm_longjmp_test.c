/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_longjmp_test.c - window and dialog procedures left by longjmp
 * (ADR-0110), as a 32-bit and as a WE program (we.mk).
 *
 *   - A window procedure left 600 times, more often than calls into a
 *     program may nest, is still called afterwards.
 *   - So is one that traps, left by the thread's exception handler, and
 *     the records of the exceptions do not stay allocated.
 *   - A procedure left into the one that sent it a message, which returns
 *     at once: the outer call's result is the outer procedure's, and the
 *     program goes on after the outer call.
 *   - A modal dialog left, as it starts and out of its loop: the dialog
 *     is gone and its owner enabled again.
 *
 * Each check is written to stdout:
 *
 *   pm_longjmp_test: <name>: ok
 *   pm_longjmp_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_longjmp_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_WINSTDFILE
#define INCL_DOS
#define INCL_DOSEXCEPTIONS
#define INCL_DOSMISC
#include <os2.h>
#include <setjmp.h>
#include <stdio.h>
#include <string.h>

#define TIMES       600         /* more than calls may nest (512) */
#define WM_LEAVE    (WM_USER + 1)
#define WM_ANSWER   (WM_USER + 2)
#define WM_TRAP     (WM_USER + 3)
#define WM_NEST     (WM_USER + 4)
#define WM_LEAVE_TO (WM_USER + 5)
#define THE_ANSWER  42
#define NESTED      7

static jmp_buf out, outer;
static int passed, total;
static HWND other;
static int leave_at_start;
static HWND dialog;

static void check(const char *name, long got, long want)
{
    char line[200];
    ULONG written;
    total++;
    if (got == want) {
        passed++;
        sprintf(line, "pm_longjmp_test: %s: ok\n", name);
    } else {
        sprintf(line, "pm_longjmp_test: %s: FAIL got %ld want %ld\n", name, got, want);
    }
    DosWrite(1, line, strlen(line), &written);
}

static MRESULT EXPENTRY proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    switch (msg) {
    case WM_LEAVE:    longjmp(out, 1);
    case WM_ANSWER:   return MRFROMLONG(THE_ANSWER);
    case WM_TRAP:     *(volatile char *)NULL = 1; return 0;
    case WM_LEAVE_TO: longjmp(outer, 1);
    case WM_NEST:
        /* No call between the longjmp and the return. */
        if (!setjmp(outer)) WinSendMsg(other, WM_LEAVE_TO, 0, 0);
        return MRFROMLONG(NESTED);
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

static MRESULT EXPENTRY dlg_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_INITDLG) {
        dialog = hwnd;
        if (leave_at_start) longjmp(out, 1);
        WinPostMsg(hwnd, WM_LEAVE, 0, 0);
    }
    if (msg == WM_LEAVE) longjmp(out, 1);
    return WinDefFileDlgProc(hwnd, msg, mp1, mp2);
}

static ULONG APIENTRY caught(PEXCEPTIONREPORTRECORD r, PEXCEPTIONREGISTRATIONRECORD reg, PCONTEXTRECORD c, PVOID d)
{
    (void)reg; (void)c; (void)d;
    if (r->ExceptionNum == XCPT_ACCESS_VIOLATION) longjmp(out, 1);
    return XCPT_CONTINUE_SEARCH;
}

static ULONG free_memory(void)
{
    ULONG bytes = 0;
    DosQuerySysInfo(QSV_MAXPRMEM, QSV_MAXPRMEM, &bytes, sizeof bytes);
    return bytes;
}

/* Send `msg`, whose procedure is left, TIMES times; how often it was. */
static int leave_often(HWND hwnd, ULONG msg)
{
    volatile int left = 0;
    volatile int i;
    for (i = 0; i < TIMES; i++) {
        if (setjmp(out)) left++;
        else WinSendMsg(hwnd, msg, 0, 0);
    }
    return left;
}

static void leave_dialog(HWND owner, int at_start, const char *gone, const char *enabled)
{
    FILEDLG fd;
    memset(&fd, 0, sizeof fd);
    fd.cbSize = sizeof fd;
    fd.fl = FDS_OPEN_DIALOG;
    fd.pfnDlgProc = dlg_proc;
    leave_at_start = at_start;
    dialog = NULLHANDLE;
    if (!setjmp(out)) WinFileDlg(HWND_DESKTOP, owner, &fd);
    check(gone, dialog && !WinIsWindow(WinQueryAnchorBlock(owner), dialog), 1);
    check(enabled, WinIsWindowEnabled(owner), TRUE);
}

int main(void)
{
    EXCEPTIONREGISTRATIONRECORD rec;
    HAB hab = WinInitialize(0);
    HMQ hmq = WinCreateMsgQueue(hab, 0);
    HWND frame, client = NULLHANDLE;
    ULONG flags = FCF_TITLEBAR | FCF_SIZEBORDER;
    ULONG before;
    char line[80];
    ULONG written;

    WinRegisterClass(hab, (PCSZ)"Left", proc, 0, 0);
    frame = WinCreateStdWindow(HWND_DESKTOP, WS_VISIBLE, &flags, (PCSZ)"Left", (PCSZ)"Left by longjmp", 0, NULLHANDLE, 1, &client);
    WinSetWindowPos(frame, NULLHANDLE, 40, 40, 300, 200, SWP_MOVE | SWP_SIZE);
    other = WinCreateWindow(client, (PCSZ)"Left", (PCSZ)"", 0, 0, 0, 10, 10, client, HWND_TOP, 2, NULL, NULL);

    check("a procedure is left", leave_often(client, WM_LEAVE), TIMES);
    check("and called again", LONGFROMMR(WinSendMsg(client, WM_ANSWER, 0, 0)), THE_ANSWER);

    rec.ExceptionHandler = (ERR)caught;
    DosSetExceptionHandler(&rec);
    before = free_memory();
    check("a trap in it is left", leave_often(client, WM_TRAP), TIMES);
    check("it is called again", LONGFROMMR(WinSendMsg(client, WM_ANSWER, 0, 0)), THE_ANSWER);
    check("the exceptions' records are freed", (long)(before - free_memory()), 0);
    DosUnsetExceptionHandler(&rec);

    check("a call left inside another", LONGFROMMR(WinSendMsg(client, WM_NEST, 0, 0)), NESTED);
    check("and the next one", LONGFROMMR(WinSendMsg(client, WM_ANSWER, 0, 0)), THE_ANSWER);

    leave_dialog(frame, 1, "a dialog left as it starts is gone", "its owner is enabled");
    leave_dialog(frame, 0, "a dialog left in its loop is gone", "its owner is enabled too");
    check("the procedure is called still", LONGFROMMR(WinSendMsg(client, WM_ANSWER, 0, 0)), THE_ANSWER);

    sprintf(line, "pm_longjmp_test: done %d/%d\n", passed, total);
    DosWrite(1, line, strlen(line), &written);
    WinDestroyWindow(frame);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    return passed == total ? 0 : 1;
}
