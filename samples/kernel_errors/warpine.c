/* SPDX-License-Identifier: GPL-3.0-or-later */
/* warpine.c - the errors of Warpine's own calls (<os2/warpine.h>). */
#include <string.h>
#include "kernel_errors.h"
#include <os2/warpine.h>

#define HANDLE_NONE   0x6FFFUL
#define MOST_QUEUES   16
#define MOST_ROUTINES 1024
#define STACK         0x10000UL

static ULONG got;

static void times(void)
{
    LONGLONG now = 0, never = 0x7FFFFFFFFFFFFFFFLL;
    DATETIME day;

    needs("WrpGetDateTime64", WrpGetDateTime64(&day, &now));
    E(WrpTime64, ERROR_INVALID_PARAMETER, "no place for it", WrpTime64(NULL));
    E(WrpGetDateTime64, ERROR_INVALID_PARAMETER, "no place for the seconds", WrpGetDateTime64(&day, NULL));
    E(WrpGetDateTime64, ERROR_INVALID_PARAMETER, "no place for the day", WrpGetDateTime64(NULL, &now));
    E(WrpLocalTime64, ERROR_INVALID_PARAMETER, "no seconds", WrpLocalTime64(NULL, &day));
    E(WrpLocalTime64, ERROR_INVALID_PARAMETER, "a year past 9999", WrpLocalTime64(&never, &day));
    E(WrpMakeTime64, ERROR_INVALID_PARAMETER, "no day", WrpMakeTime64(NULL, &now));
    day.year = 0;
    E(WrpMakeTime64, ERROR_INVALID_PARAMETER, "the year 0", WrpMakeTime64(&day, &now));
    day.year = 2100;
    day.month = 2;
    day.day = 29;
    E(WrpMakeTime64, ERROR_TS_DATETIME, "a 29 February there is not", WrpMakeTime64(&day, &now));
}

static void large_memory(void)
{
    ULONGLONG size = 0, more = 0x100000000ULL;
    PVOID block = NULL;
    ULONG flags;

    E(WrpAllocMem, ERROR_INVALID_PARAMETER, "no bytes", WrpAllocMem(&block, &size, PAG_READ));
    size = 4096;
    E(WrpAllocMem, ERROR_INVALID_PARAMETER, "no place for the block", WrpAllocMem(NULL, &size, PAG_READ));
    E(WrpAllocMem, ERROR_INVALID_PARAMETER, "no size", WrpAllocMem(&block, NULL, PAG_READ));
    E(WrpAllocMem, ERROR_INVALID_PARAMETER, "the size and the block at one place", WrpAllocMem((PPVOID)&size, &size, PAG_READ));
    E(WrpAllocMem, ERROR_INVALID_PARAMETER, "no access", WrpAllocMem(&block, &size, PAG_COMMIT));
    E(WrpAllocMem, ERROR_NOT_ENOUGH_MEMORY, "4 GB where there are not so many", WrpAllocMem(&block, &more, PAG_READ));

    needs("WrpAllocMem", WrpAllocMem(&block, &size, PAG_READ | PAG_WRITE | PAG_COMMIT));
    E(WrpSetMem, ERROR_INVALID_PARAMETER, "no size", WrpSetMem(block, NULL, PAG_READ));
    E(WrpQueryMem, ERROR_INVALID_PARAMETER, "no size", WrpQueryMem(block, NULL, &flags));
    E(WrpQueryMem, ERROR_INVALID_PARAMETER, "no place for the flags", WrpQueryMem(block, &size, NULL));
    size = 0;
    E(WrpQueryMem, ERROR_INVALID_PARAMETER, "no bytes", WrpQueryMem(block, &size, &flags));
    needs("DosFreeMem", DosFreeMem(block));
}

static void locales_and_version(void)
{
    static char text[WRP_LANGUAGES_MAX + 1];
    WRPVERSION version;

    E(WrpQueryLocale, ERROR_INVALID_PARAMETER, "no such category", WrpQueryLocale(99, (PSZ)text, sizeof text));
    E(WrpQueryLocale, ERROR_INVALID_PARAMETER, "no buffer", WrpQueryLocale(WRP_LC_TIME, NULL, sizeof text));
    E(WrpQueryLocale, ERROR_BUFFER_OVERFLOW, "1 byte for it", WrpQueryLocale(WRP_LC_TIME, (PSZ)text, 1));

    E(WrpQueryLanguages, ERROR_INVALID_PARAMETER, "no buffer", WrpQueryLanguages(NULL, NULL, sizeof text));
    E(WrpQueryLanguages, ERROR_BUFFER_OVERFLOW, "1 byte for them", WrpQueryLanguages((PCSZ)"en:de:ja:zh_TW", (PSZ)text, 0));
    memset(text, 'e', sizeof text - 1);
    E(WrpQueryLanguages, ERROR_INVALID_PARAMETER, "a list of 1,024 bytes", WrpQueryLanguages((PCSZ)text, (PSZ)text, sizeof text));

    E(WrpQueryVersion, ERROR_INVALID_PARAMETER, "no record", WrpQueryVersion(NULL));
    version.cb = sizeof version.cb;
    E(WrpQueryVersion, ERROR_INVALID_PARAMETER, "a record of 4 bytes", WrpQueryVersion(&version));
}

static APIRET last_routine;

static VOID APIENTRY nothing_to_do(PVOID arg) { (void)arg; }

/* A thread's end runs its routines: these are another thread's. */
static VOID APIENTRY many_routines(ULONG_PTR arg)
{
    ULONG i;
    (void)arg;
    last_routine = NO_ERROR;
    for (i = 0; i < MOST_ROUTINES && last_routine == NO_ERROR; i++) last_routine = WrpAtThreadEnd(nothing_to_do, NULL);
    if (last_routine == NO_ERROR) last_routine = WrpAtThreadEnd(nothing_to_do, NULL);
}

static void thread_end(void)
{
    TID tid;
    E(WrpAtThreadEnd, ERROR_INVALID_PARAMETER, "no routine", WrpAtThreadEnd(NULL, NULL));
    needs("DosCreateThread", DosCreateThread(&tid, many_routines, 0, CREATE_READY, STACK));
    needs("DosWaitThread", DosWaitThread(&tid, DCWW_WAIT));
    E(WrpAtThreadEnd, ERROR_NOT_ENOUGH_MEMORY, "a 1,025th routine", last_routine);
}

static void io_queues(void)
{
    HIOQ queues[MOST_QUEUES], more;
    WRPIOREQUEST request;
    WRPIORESULT result;
    ULONG i;

    memset(&request, 0, sizeof request);
    E(WrpIoOpenQueue, ERROR_INVALID_PARAMETER, "no place for the handle", WrpIoOpenQueue(NULL, 1, 0));
    E(WrpIoOpenQueue, ERROR_INVALID_PARAMETER, "a depth of 0", WrpIoOpenQueue(&more, 0, 0));
    E(WrpIoOpenQueue, ERROR_INVALID_PARAMETER, "a depth of 1,025", WrpIoOpenQueue(&more, WRPIO_MAX_DEPTH + 1, 0));
    E(WrpIoOpenQueue, ERROR_INVALID_HANDLE, "no such event semaphore", WrpIoOpenQueue(&more, 1, HANDLE_NONE));
    for (i = 0; i < MOST_QUEUES; i++) needs("WrpIoOpenQueue", WrpIoOpenQueue(&queues[i], 1, 0));
    E(WrpIoOpenQueue, ERROR_TOO_MANY_HANDLES, "a 17th queue", WrpIoOpenQueue(&more, 1, 0));

    E(WrpIoStart, ERROR_INVALID_HANDLE, "no such queue", WrpIoStart(HANDLE_NONE, &request, 1, &got));
    E(WrpIoStart, ERROR_INVALID_PARAMETER, "a request of no size", WrpIoStart(queues[0], &request, 1, &got));
    E(WrpIoStart, ERROR_INVALID_PARAMETER, "no request", WrpIoStart(queues[0], NULL, 1, &got));
    E(WrpIoCollect, ERROR_INVALID_HANDLE, "no such queue", WrpIoCollect(HANDLE_NONE, &result, 1, &got, SEM_IMMEDIATE_RETURN));
    E(WrpIoCollect, ERROR_INVALID_PARAMETER, "no results asked for", WrpIoCollect(queues[0], &result, 0, &got, SEM_IMMEDIATE_RETURN));
    E(WrpIoCollect, ERROR_INVALID_PARAMETER, "no place for them", WrpIoCollect(queues[0], NULL, 1, &got, SEM_IMMEDIATE_RETURN));
    E(WrpIoCollect, ERROR_TIMEOUT, "nothing started", WrpIoCollect(queues[0], &result, 1, &got, SEM_IMMEDIATE_RETURN));
    for (i = 0; i < MOST_QUEUES; i++) needs("WrpIoCloseQueue", WrpIoCloseQueue(queues[i]));
    E(WrpIoCloseQueue, ERROR_INVALID_HANDLE, "closed already", WrpIoCloseQueue(queues[0]));
}

static void windows(void)
{
    WRPHOSTNOTE note;

    E(WrpNotifyHost, ERROR_INVALID_PARAMETER, "no record", WrpNotifyHost(NULL));
    memset(&note, 0, sizeof note);
    note.cb = sizeof note;
    E(WrpNotifyHost, ERROR_INVALID_PARAMETER, "no summary", WrpNotifyHost(&note));
    note.pszSummary = (PCSZ)"kernel_errors";
    E(WrpNotifyHost, ERROR_NOT_SUPPORTED, "a program without a desktop", WrpNotifyHost(&note));
    E(WrpSetWindowInputType, ERROR_INVALID_PARAMETER, "no such type", WrpSetWindowInputType(NULLHANDLE, 99));
    E(WrpSetWindowInputType, ERROR_INVALID_HANDLE, "no such window", WrpSetWindowInputType(NULLHANDLE, WRP_INPUT_TEXT));
}

/* What language runtimes call. */
static void runtimes(void)
{
    PVOID tables, memory;
    ULONG eip, esp;

    needs("DosAllocMem", DosAllocMem(&memory, 4096, PAG_COMMIT | PAG_READ | PAG_WRITE));
    E(WrpRegisterUnwindTables, ERROR_INVALID_ADDRESS, "no module's", WrpRegisterUnwindTables(memory));
    E(WrpDeregisterUnwindTables, ERROR_INVALID_ADDRESS, "not registered", WrpDeregisterUnwindTables(memory));
    E(WrpQueryUnwindTables, ERROR_INVALID_PARAMETER, "no place for it", WrpQueryUnwindTables((PVOID)(ULONG_PTR)runtimes, NULL));
    E(WrpQueryUnwindTables, ERROR_INVALID_ADDRESS, "no module's code", WrpQueryUnwindTables(memory, &tables));
    E(WrpQueryRuntimeBlock, ERROR_INVALID_PARAMETER, "no place for it", WrpQueryRuntimeBlock(NULL));
    E(WrpQueryCallbackCaller, ERROR_INVALID_PARAMETER, "no call there", WrpQueryCallbackCaller(0, &eip, &esp));
    E(WrpLeaveCallback, ERROR_INVALID_PARAMETER, "no call there", WrpLeaveCallback(0));
    DosFreeMem(memory);
}

void warpines_own(void)
{
    times();
    large_memory();
    locales_and_version();
    thread_end();
    io_queues();
    windows();
    runtimes();
}
