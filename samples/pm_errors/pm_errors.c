/* SPDX-License-Identifier: GPL-3.0-or-later */
/* pm_errors.c - every error of PM's window calls that a program can
 * provoke, a line each (ADR-0249 decision 1). The lines and
 * targets/call_errors.toml say the same, which the integration test checks
 * at both widths. */
#include <stdio.h>
#include <string.h>
#include "pm_errors.h"

HAB hab;
HMQ hmq;
HWND frame, client;
CHAR long_name[300];
PVOID nothing;
static int shown, failed;

void forget(void) { WinGetLastError(hab); }

void gives(const char *call, const char *name, ULONG want, BOOL answered, const char *when)
{
    ULONG got = ERRORIDERROR(WinGetLastError(hab));
    if (answered && got == want) { shown++; printf("ok   %s %s: %s\n", call, name, when); return; }
    failed++;
    printf("FAIL %s %s: %s: %s, error 0x%04lX\n", call, name, when, answered ? "it failed" : "it did not fail", (unsigned long)got);
}

void answers(const char *call, const char *name, ULONG want, ULONG got, const char *when)
{
    if (got == want) { shown++; printf("ok   %s %s: %s\n", call, name, when); return; }
    failed++;
    printf("FAIL %s %s: %s: it answered %lu\n", call, name, when, (unsigned long)got);
}

void needs(const char *what, BOOL worked)
{
    if (worked) return;
    failed++;
    printf("FAIL needs %s: error 0x%04lX\n", what, (unsigned long)ERRORIDERROR(WinGetLastError(hab)));
}

static VOID APIENTRY without_queue(ULONG_PTR arg)
{
    (void)arg;
    windows_without_queue();
    messages_without_queue();
    drawing_without_queue();
    printing_without_queue();
}

static MRESULT EXPENTRY client_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

int main(void)
{
    ULONG flags = FCF_TITLEBAR | FCF_SIZEBORDER;
    TID tid;

    memset(long_name, 'x', sizeof long_name - 1);
    hab = WinInitialize(0);
    hmq = WinCreateMsgQueue(hab, 0);
    needs("memory without pages", DosAllocMem(&nothing, 4096, PAG_READ | PAG_WRITE) == NO_ERROR);
    needs("a class", WinRegisterClass(hab, (PCSZ)"PmErrors", client_proc, 0, 8));
    frame = WinCreateStdWindow(HWND_DESKTOP, 0, &flags, (PCSZ)"PmErrors", (PCSZ)"PM errors", 0, NULLHANDLE, 1, &client);
    needs("a window", frame != NULLHANDLE && client != NULLHANDLE);
    WinSetWindowPos(frame, HWND_TOP, 50, 50, 300, 200, SWP_SIZE | SWP_MOVE | SWP_SHOW);

    windows();
    messages();
    drawing();
    graphics();
    names();
    dialogs();
    shell();
    printing();
    drag();
    help();
    needs("a thread", DosCreateThread(&tid, without_queue, 0, 0, 65536) == NO_ERROR);
    DosWaitThread(&tid, DCWW_WAIT);

    WinDestroyWindow(frame);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    printf("pm_errors: done, %d shown, %d failed\n", shown, failed);
    return failed ? 1 : 0;
}
