/* SPDX-License-Identifier: GPL-3.0-or-later */
/* semaphores.c - the errors of the calls on event, mutex and muxwait
 * semaphores, and of the timers that post one. */
#include <stdio.h>
#include <string.h>
#include "kernel_errors.h"

/* No semaphore has it, and no flag either. */
#define NONE 0x6FFFUL
/* The records of a muxwait list. */
#define MOST_RECORDS 64
#define STACK        16384

/* A page no thread can write: reserved, not committed. */
static PULONG no_page;

/* What a thread waits for, and what the thread that ends does first. */
static HEV  an_event, taken;
static HMTX a_mutex;
static HMUX a_list;

static void APIENTRY waits_for_event(ULONG_PTR unused) { (void)unused; DosWaitEventSem(an_event, 10000); }
static void APIENTRY waits_for_mutex(ULONG_PTR unused) { (void)unused; if (DosRequestMutexSem(a_mutex, 10000) == NO_ERROR) DosReleaseMutexSem(a_mutex); }
static void APIENTRY waits_for_list(ULONG_PTR unused) { ULONG user; (void)unused; DosWaitMuxWaitSem(a_list, 10000, &user); }
static void APIENTRY keeps_mutex(ULONG_PTR unused) { (void)unused; DosRequestMutexSem(a_mutex, SEM_INDEFINITE_WAIT); DosPostEventSem(taken); }

static TID thread(PFNTHREAD what)
{
    TID tid = 0;
    needs("DosCreateThread", DosCreateThread(&tid, what, 0, CREATE_READY, STACK));
    return tid;
}

/* The mutex, owned by a thread that has ended. */
static void lose_its_owner(void)
{
    TID tid = thread(keeps_mutex);
    DosWaitThread(&tid, DCWW_WAIT);
}

static void events(void)
{
    HEV h = 0;
    ULONG n;
    TID tid;

    E(DosCreateEventSem, ERROR_INVALID_PARAMETER, "no such flag", DosCreateEventSem(NULL, &h, NONE, FALSE));
    E(DosCreateEventSem, ERROR_INVALID_NAME, "a name outside \\SEM32", DosCreateEventSem((PSZ)"\\ERR\\A", &h, 0, FALSE));
    needs("DosCreateEventSem", DosCreateEventSem((PSZ)"\\SEM32\\ERRORS\\A", &h, 0, FALSE));
    E(DosCreateEventSem, ERROR_DUPLICATE_NAME, "a name in use", DosCreateEventSem((PSZ)"\\SEM32\\ERRORS\\A", &an_event, 0, FALSE));
    E(DosOpenEventSem, ERROR_INVALID_PARAMETER, "a name, and a handle that is not 0", DosOpenEventSem((PSZ)"\\SEM32\\ERRORS\\A", &h));
    E(DosOpenEventSem, ERROR_INVALID_NAME, "a name outside \\SEM32", DosOpenEventSem((PSZ)"\\ERR\\A", &h));
    E(DosOpenEventSem, ERROR_SEM_NOT_FOUND, "no such name", DosOpenEventSem((PSZ)"\\SEM32\\ERRORS\\B", &h));
    needs("DosCloseEventSem", DosCloseEventSem(h));
    E(DosOpenEventSem, ERROR_INVALID_HANDLE, "one that is gone", DosOpenEventSem(NULL, &h));
    E(DosCloseEventSem, ERROR_INVALID_HANDLE, "one that is gone", DosCloseEventSem(h));
    E(DosResetEventSem, ERROR_INVALID_HANDLE, "one that is gone", DosResetEventSem(h, &n));
    E(DosPostEventSem, ERROR_INVALID_HANDLE, "one that is gone", DosPostEventSem(h));
    E(DosWaitEventSem, ERROR_INVALID_HANDLE, "one that is gone", DosWaitEventSem(h, 0));
    E(DosQueryEventSem, ERROR_INVALID_HANDLE, "one that is gone", DosQueryEventSem(h, &n));

    needs("DosCreateEventSem", DosCreateEventSem(NULL, &an_event, 0, FALSE));
    E(DosResetEventSem, ERROR_ALREADY_RESET, "not posted since the last time", DosResetEventSem(an_event, &n));
    E(DosWaitEventSem, ERROR_TIMEOUT, "not posted, and no time to wait", DosWaitEventSem(an_event, SEM_IMMEDIATE_RETURN));
    E(DosQueryEventSem, ERROR_INVALID_PARAMETER, "no memory for the answer", DosQueryEventSem(an_event, no_page));
    tid = thread(waits_for_event);
    DosSleep(200);
    E(DosCloseEventSem, ERROR_SEM_BUSY, "a thread waits for it", DosCloseEventSem(an_event));
    needs("DosPostEventSem", DosPostEventSem(an_event));
    DosWaitThread(&tid, DCWW_WAIT);
    E(DosPostEventSem, ERROR_ALREADY_POSTED, "posted before", DosPostEventSem(an_event));
    DosCloseEventSem(an_event);
}

static void mutexes(void)
{
    HMTX h = 0;
    PID pid;
    TID tid;
    ULONG n;

    E(DosCreateMutexSem, ERROR_INVALID_PARAMETER, "no such flag", DosCreateMutexSem(NULL, &h, NONE, FALSE));
    needs("DosCreateMutexSem", DosCreateMutexSem((PSZ)"\\SEM32\\ERRORS\\M", &a_mutex, 0, FALSE));
    E(DosCreateMutexSem, ERROR_DUPLICATE_NAME, "a name in use", DosCreateMutexSem((PSZ)"\\SEM32\\ERRORS\\M", &h, 0, FALSE));
    E(DosOpenMutexSem, ERROR_SEM_NOT_FOUND, "no such name", DosOpenMutexSem((PSZ)"\\SEM32\\ERRORS\\N", &h));
    h = a_mutex;
    E(DosOpenMutexSem, ERROR_INVALID_PARAMETER, "a name, and a handle that is not 0", DosOpenMutexSem((PSZ)"\\SEM32\\ERRORS\\M", &h));
    h = NONE;
    E(DosOpenMutexSem, ERROR_INVALID_HANDLE, "no such semaphore", DosOpenMutexSem(NULL, &h));
    E(DosCloseMutexSem, ERROR_INVALID_HANDLE, "no such semaphore", DosCloseMutexSem(NONE));
    E(DosRequestMutexSem, ERROR_INVALID_HANDLE, "no such semaphore", DosRequestMutexSem(NONE, 0));
    E(DosReleaseMutexSem, ERROR_INVALID_HANDLE, "no such semaphore", DosReleaseMutexSem(NONE));
    E(DosQueryMutexSem, ERROR_INVALID_HANDLE, "no such semaphore", DosQueryMutexSem(NONE, &pid, &tid, &n));
    E(DosQueryMutexSem, ERROR_INVALID_PARAMETER, "no memory for one of the answers", DosQueryMutexSem(a_mutex, &pid, &tid, no_page));
    E(DosReleaseMutexSem, ERROR_NOT_OWNER, "another's, or nobody's", DosReleaseMutexSem(a_mutex));

    needs("DosRequestMutexSem", DosRequestMutexSem(a_mutex, SEM_IMMEDIATE_RETURN));
    tid = thread(waits_for_mutex);
    DosSleep(200);
    E(DosCloseMutexSem, ERROR_SEM_BUSY, "a thread waits for it", DosCloseMutexSem(a_mutex));
    needs("DosReleaseMutexSem", DosReleaseMutexSem(a_mutex));
    DosWaitThread(&tid, DCWW_WAIT);

    lose_its_owner();
    E(DosQueryMutexSem, ERROR_SEM_OWNER_DIED, "its owner ended", DosQueryMutexSem(a_mutex, &pid, &tid, &n));
    E(DosRequestMutexSem, ERROR_SEM_OWNER_DIED, "its owner ended", DosRequestMutexSem(a_mutex, 0));
    DosReleaseMutexSem(a_mutex);
    DosCloseMutexSem(a_mutex);
    /* One that another thread keeps, which waits meanwhile. */
    needs("DosCreateMutexSem", DosCreateMutexSem(NULL, &a_mutex, 0, FALSE));
}

static APIRET list_of(ULONG count, PSEMRECORD records, ULONG flags) { HMUX h; return DosCreateMuxWaitSem(NULL, &h, count, records, flags); }

static void lists(void)
{
    HEV event;
    HMUX h;
    TID tid;
    SEMRECORD r[MOST_RECORDS + 1], got[1];
    ULONG n, flags, user, i;
    APIRET rc;

    needs("DosCreateEventSem", DosCreateEventSem(NULL, &event, 0, FALSE));
    for (i = 0; i <= MOST_RECORDS; i++) { r[i].hsemCur = (HSEM)event; r[i].ulUser = i; }
    E(DosCreateMuxWaitSem, ERROR_INVALID_PARAMETER, "neither any nor all", list_of(1, r, 0));
    E(DosCreateMuxWaitSem, ERROR_TOO_MANY_SEMAPHORES, "65 records", list_of(MOST_RECORDS + 1, r, DCMW_WAIT_ANY));
    E(DosCreateMuxWaitSem, ERROR_DUPLICATE_HANDLE, "a semaphore twice", list_of(2, r, DCMW_WAIT_ANY));
    r[1].hsemCur = (HSEM)a_mutex;
    E(DosCreateMuxWaitSem, ERROR_WRONG_TYPE, "an event and a mutex", list_of(2, r, DCMW_WAIT_ANY));
    r[1].hsemCur = (HSEM)NONE;
    E(DosCreateMuxWaitSem, ERROR_INVALID_HANDLE, "no such semaphore", list_of(2, r, DCMW_WAIT_ANY));
    E(DosCreateMuxWaitSem, ERROR_INVALID_NAME, "a name outside \\SEM32", DosCreateMuxWaitSem((PSZ)"\\ERR\\L", &h, 0, NULL, DCMW_WAIT_ANY));
    needs("DosCreateMuxWaitSem", DosCreateMuxWaitSem((PSZ)"\\SEM32\\ERRORS\\L", &h, 0, NULL, DCMW_WAIT_ANY));
    E(DosCreateMuxWaitSem, ERROR_DUPLICATE_NAME, "a name in use", DosCreateMuxWaitSem((PSZ)"\\SEM32\\ERRORS\\L", &a_list, 0, NULL, DCMW_WAIT_ANY));
    E(DosOpenMuxWaitSem, ERROR_INVALID_PARAMETER, "a name, and a handle that is not 0", DosOpenMuxWaitSem((PSZ)"\\SEM32\\ERRORS\\L", &h));
    E(DosOpenMuxWaitSem, ERROR_SEM_NOT_FOUND, "no such name", DosOpenMuxWaitSem((PSZ)"\\SEM32\\ERRORS\\K", &h));
    DosCloseMuxWaitSem(h);
    E(DosOpenMuxWaitSem, ERROR_INVALID_HANDLE, "one that is gone", DosOpenMuxWaitSem(NULL, &h));
    E(DosCloseMuxWaitSem, ERROR_INVALID_HANDLE, "one that is gone", DosCloseMuxWaitSem(h));
    E(DosWaitMuxWaitSem, ERROR_INVALID_HANDLE, "one that is gone", DosWaitMuxWaitSem(h, 0, &user));
    E(DosAddMuxWaitSem, ERROR_INVALID_HANDLE, "a list that is gone", DosAddMuxWaitSem(h, r));
    E(DosDeleteMuxWaitSem, ERROR_INVALID_HANDLE, "a list that is gone", DosDeleteMuxWaitSem(h, (HSEM)event));
    n = 1;
    E(DosQueryMuxWaitSem, ERROR_INVALID_HANDLE, "one that is gone", DosQueryMuxWaitSem(h, &n, got, &flags));

    /* A list of one event. */
    needs("DosCreateMuxWaitSem", DosCreateMuxWaitSem(NULL, &a_list, 1, r, DCMW_WAIT_ANY));
    E(DosWaitMuxWaitSem, ERROR_INVALID_PARAMETER, "no memory for the answer", DosWaitMuxWaitSem(a_list, 0, no_page));
    E(DosWaitMuxWaitSem, ERROR_TIMEOUT, "not posted, and no time to wait", DosWaitMuxWaitSem(a_list, 0, &user));
    E(DosQueryMuxWaitSem, ERROR_INVALID_PARAMETER, "no memory for one of the answers", DosQueryMuxWaitSem(a_list, &n, got, no_page));
    n = 0;
    E(DosQueryMuxWaitSem, ERROR_PARAM_TOO_SMALL, "room for no record", DosQueryMuxWaitSem(a_list, &n, got, &flags));
    E(DosAddMuxWaitSem, ERROR_INVALID_PARAMETER, "no memory with a record", DosAddMuxWaitSem(a_list, (PSEMRECORD)no_page));
    E(DosAddMuxWaitSem, ERROR_DUPLICATE_HANDLE, "a semaphore of the list", DosAddMuxWaitSem(a_list, r));
    r[1].hsemCur = (HSEM)a_mutex;
    E(DosAddMuxWaitSem, ERROR_WRONG_TYPE, "a mutex to events", DosAddMuxWaitSem(a_list, &r[1]));
    tid = thread(waits_for_list);
    DosSleep(200);
    E(DosCloseMuxWaitSem, ERROR_SEM_BUSY, "a thread waits for it", DosCloseMuxWaitSem(a_list));
    DosPostEventSem(event);
    DosWaitThread(&tid, DCWW_WAIT);
    do {
        needs("DosCreateEventSem", DosCreateEventSem(NULL, (PHEV)&r[1].hsemCur, 0, FALSE));
        rc = DosAddMuxWaitSem(a_list, &r[1]);
    } while (rc == NO_ERROR);
    E(DosAddMuxWaitSem, ERROR_TOO_MANY_SEMAPHORES, "a list of 64", rc);
    DosCloseMuxWaitSem(a_list);

    /* A list of one mutex, whose owner ends. */
    r[0].hsemCur = (HSEM)a_mutex;
    needs("DosCreateMuxWaitSem", DosCreateMuxWaitSem(NULL, &a_list, 1, r, DCMW_WAIT_ALL));
    lose_its_owner();
    n = 1;
    E(DosQueryMuxWaitSem, ERROR_SEM_OWNER_DIED, "a mutex whose owner ended", DosQueryMuxWaitSem(a_list, &n, got, &flags));
    E(DosWaitMuxWaitSem, ERROR_SEM_OWNER_DIED, "a mutex whose owner ended", DosWaitMuxWaitSem(a_list, 0, &user));
    needs("DosDeleteMuxWaitSem", DosDeleteMuxWaitSem(a_list, (HSEM)a_mutex));
    E(DosDeleteMuxWaitSem, ERROR_EMPTY_MUXWAIT, "a list without records", DosDeleteMuxWaitSem(a_list, (HSEM)a_mutex));
    E(DosWaitMuxWaitSem, ERROR_EMPTY_MUXWAIT, "a list without records", DosWaitMuxWaitSem(a_list, 0, &user));
    DosCloseMuxWaitSem(a_list);
    DosCloseEventSem(event);
}

static void timers(void)
{
    HEV own, shared;
    HTIMER timer = 0, last = 0;
    APIRET rc;

    needs("DosCreateEventSem", DosCreateEventSem(NULL, &own, 0, FALSE));
    needs("DosCreateEventSem", DosCreateEventSem(NULL, &shared, DC_SEM_SHARED, FALSE));
    E(DosStartTimer, ERROR_TS_SEMHANDLE, "a semaphore that is not shared", DosStartTimer(1000, (HSEM)own, &timer));
    E(DosAsyncTimer, ERROR_TS_SEMHANDLE, "a semaphore that is not shared", DosAsyncTimer(1000, (HSEM)own, &timer));
    while ((rc = DosStartTimer(10000, (HSEM)shared, &timer)) == NO_ERROR) last = timer;
    E(DosStartTimer, ERROR_TS_NOTIMER, "64 timers run", rc);
    for (timer = last; DosStopTimer(timer) == NO_ERROR; timer--) ;
    E(DosStopTimer, ERROR_TS_HANDLE, "one that was stopped", DosStopTimer(last));
    DosCloseEventSem(own);
    DosCloseEventSem(shared);
}

void semaphores(void)
{
    PVOID page;
    needs("DosAllocMem", DosAllocMem(&page, 4096, PAG_READ | PAG_WRITE));
    no_page = page;
    needs("DosCreateEventSem", DosCreateEventSem(NULL, &taken, 0, FALSE));
    events();
    mutexes();
    lists();
    timers();
    DosFreeMem(page);
}
