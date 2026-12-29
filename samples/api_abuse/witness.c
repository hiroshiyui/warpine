/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * witness.c - a well-behaved program in the session of one that is not
 * (ADR-0244 rule 4): it does the same work over and over, and every result
 * must be the right one. It ends after `ms` milliseconds, or once the file
 * WITNESS.END is there.
 */
#include "abuse.h"
#include <stdio.h>
#include <string.h>

static int wrong;

static int told_to_end(void)
{
    FILESTATUS3 status;
    return !DosQueryPathInfo((PCSZ)"WITNESS.END", FIL_STANDARD, &status, sizeof status);
}

static void check(const char *what, ULONG got, ULONG want, ULONG round)
{
    if (got == want) return;
    if (wrong++ < 20) printf("FAIL witness: %s: %lu, not %lu, round %lu\n", what, (unsigned long)got, (unsigned long)want, (unsigned long)round);
}

int witness(ULONG ms)
{
    HEV event = 0, arrival = 0;
    HMTX mutex = 0;
    HQUEUE queue = 0;
    PVOID shared = NULL;
    ULONG round = 0, start = now_ms();

    check("DosCreateEventSem", DosCreateEventSem((PCSZ)"\\SEM32\\WITNESS\\EV", &event, 0, FALSE), 0, 0);
    check("DosCreateEventSem", DosCreateEventSem((PCSZ)"\\SEM32\\WITNESS\\QUE", &arrival, 0, FALSE), 0, 0);
    check("DosCreateMutexSem", DosCreateMutexSem((PCSZ)"\\SEM32\\WITNESS\\MTX", &mutex, 0, FALSE), 0, 0);
    check("DosCreateQueue", DosCreateQueue(&queue, QUE_FIFO, (PCSZ)"\\QUEUES\\WITNESS.QUE"), 0, 0);
    check("DosAllocSharedMem", DosAllocSharedMem(&shared, (PCSZ)"\\SHAREMEM\\WITNESS", PAGE, PAG_COMMIT | PAG_READ | PAG_WRITE), 0, 0);
    printf("witness: ready\n");
    for (; !wrong && now_ms() - start < ms && !told_to_end(); round++) {
        HFILE h = 0;
        ULONG n = 0, action = 0, posted = 0, value = round * 2654435761UL;
        unsigned char text[64], back[64];
        PVOID again = NULL, block = NULL, element = NULL;
        REQUESTDATA request = { 0 };
        BYTE priority = 0;

        memset(text, (int)(value >> 24), sizeof text);
        memcpy(text, &value, sizeof value);
        check("DosOpen", DosOpen((PCSZ)"WITNESS.DAT", &h, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                                 OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYREADWRITE, NULL), 0, round);
        check("DosWrite", DosWrite(h, text, sizeof text, &n), 0, round);
        check("DosSetFilePtr", DosSetFilePtr(h, 0, FILE_BEGIN, &n), 0, round);
        check("DosRead", DosRead(h, back, sizeof back, &n), 0, round);
        check("what was read", n == sizeof back && !memcmp(text, back, sizeof back), 1, round);
        check("DosClose", DosClose(h), 0, round);

        check("DosGetNamedSharedMem", DosGetNamedSharedMem(&again, (PCSZ)"\\SHAREMEM\\WITNESS", PAG_READ | PAG_WRITE), 0, round);
        if (again) { *(volatile ULONG *)again = value; check("shared memory", *(volatile ULONG *)shared, value, round); }
        check("where it is", again == shared, 1, round);

        check("DosPostEventSem", DosPostEventSem(event), 0, round);
        check("DosWaitEventSem", DosWaitEventSem(event, 5000), 0, round);
        check("DosResetEventSem", DosResetEventSem(event, &posted), 0, round);
        check("posts", posted, 1, round);
        check("DosRequestMutexSem", DosRequestMutexSem(mutex, 5000), 0, round);
        check("DosReleaseMutexSem", DosReleaseMutexSem(mutex), 0, round);

        check("DosWriteQueue", DosWriteQueue(queue, value, 4, shared, 0), 0, round);
        check("DosReadQueue", DosReadQueue(queue, &request, &n, &element, 0, DCWW_NOWAIT, &priority, arrival), 0, round);
        check("DosWaitEventSem of the queue", DosWaitEventSem(arrival, 0), round == 0 ? ERROR_TIMEOUT : 0, round);
        if (round) check("DosResetEventSem of the queue", DosResetEventSem(arrival, &posted), 0, round);
        check("the element", request.ulData == value && element == shared && n == 4, 1, round);

        check("DosAllocMem", DosAllocMem(&block, 16 * PAGE, PAG_COMMIT | PAG_READ | PAG_WRITE), 0, round);
        if (block) {
            memset(block, (int)round, 16 * PAGE);
            check("its memory", ((unsigned char *)block)[16 * PAGE - 1], round & 0xFF, round);
            check("DosFreeMem", DosFreeMem(block), 0, round);
        }
        DosSleep(1);
    }
    DosDelete((PCSZ)"WITNESS.DAT");
    check("DosCloseQueue", DosCloseQueue(queue), 0, round);
    check("DosCloseMutexSem", DosCloseMutexSem(mutex), 0, round);
    check("DosCloseEventSem", DosCloseEventSem(event), 0, round);
    check("DosCloseEventSem", DosCloseEventSem(arrival), 0, round);
    check("DosFreeMem of the shared memory", DosFreeMem(shared), 0, round);
    printf("witness: done, %lu rounds, %d wrong\n", (unsigned long)round, wrong);
    return wrong != 0;
}
