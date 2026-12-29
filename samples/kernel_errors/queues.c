/* SPDX-License-Identifier: GPL-3.0-or-later */
/* queues.c - the errors of the calls on queues. What only a queue of
 * another process answers, xqueue_test shows. */
#include <stdio.h>
#include "kernel_errors.h"

#define NAME  "\\QUEUES\\ERRORS"
#define NONE  0x6FFFUL
#define STACK 16384
/* Warpine's bound on the named queues of a process. */
#define MOST_QUEUES   64

static HQUEUE queue;
static HEV    event, another;
static REQUESTDATA request;
static ULONG  size, element;
static PVOID  data;
static BYTE   priority;

static APIRET take(HQUEUE hq, ULONG code, BOOL32 wait, HEV hev) { return DosReadQueue(hq, &request, &size, &data, code, wait, &priority, hev); }
static APIRET look(HQUEUE hq, ULONG after, BOOL32 wait, HEV hev)
{
    element = after;
    return DosPeekQueue(hq, &request, &size, &data, &element, wait, &priority, hev);
}
static void APIENTRY closes_queue(ULONG_PTR unused) { (void)unused; DosSleep(200); DosCloseQueue(queue); }

static void full(void)
{
    static HQUEUE some[MOST_QUEUES + 1];
    char name[40];
    ULONG n;
    APIRET rc = NO_ERROR;

    for (n = 0; n <= MOST_QUEUES; n++) {
        sprintf(name, NAME "\\%lu", (unsigned long)n);
        rc = DosCreateQueue(&some[n], QUE_FIFO, (PSZ)name);
        if (rc != NO_ERROR) break;
    }
    E(DosCreateQueue, ERROR_QUE_NO_MEMORY, "64 queues are there", rc);
    while (n > 0) DosCloseQueue(some[--n]);
}

void queues(void)
{
    HQUEUE again;
    PID owner;
    TID tid = 0;

    needs("DosCreateEventSem", DosCreateEventSem(NULL, &event, 0, FALSE));
    needs("DosCreateEventSem", DosCreateEventSem(NULL, &another, 0, FALSE));
    E(DosCreateQueue, ERROR_INVALID_PARAMETER, "no such order", DosCreateQueue(&queue, 3, (PSZ)NAME));
    E(DosCreateQueue, ERROR_INVALID_PARAMETER, "no such flag", DosCreateQueue(&queue, 8, (PSZ)NAME));
    E(DosCreateQueue, ERROR_QUE_INVALID_NAME, "a name outside \\QUEUES", DosCreateQueue(&queue, QUE_FIFO, (PSZ)"\\ERRORS"));
    E(DosOpenQueue, ERROR_QUE_NAME_NOT_EXIST, "no such queue", DosOpenQueue(&owner, &again, (PSZ)NAME));
    needs("DosCreateQueue", DosCreateQueue(&queue, QUE_FIFO, (PSZ)NAME));
    E(DosCreateQueue, ERROR_QUE_DUPLICATE, "a name in use", DosCreateQueue(&again, QUE_FIFO, (PSZ)NAME));
    full();

    E(DosReadQueue, ERROR_QUE_INVALID_WAIT, "2", take(queue, 0, 2, event));
    E(DosPeekQueue, ERROR_QUE_INVALID_WAIT, "2", look(queue, 0, 2, event));
    E(DosReadQueue, ERROR_INVALID_PARAMETER, "no wait and no semaphore", take(queue, 0, DCWW_NOWAIT, 0));
    E(DosPeekQueue, ERROR_INVALID_PARAMETER, "no wait and no semaphore", look(queue, 0, DCWW_NOWAIT, 0));
    E(DosReadQueue, ERROR_QUE_EMPTY, "no element", take(queue, 0, DCWW_NOWAIT, event));
    E(DosPeekQueue, ERROR_QUE_EMPTY, "no element", look(queue, 0, DCWW_NOWAIT, event));
    E(DosReadQueue, ERROR_INVALID_PARAMETER, "another semaphore than the first", take(queue, 0, DCWW_NOWAIT, another));
    E(DosPeekQueue, ERROR_INVALID_PARAMETER, "another semaphore than the first", look(queue, 0, DCWW_NOWAIT, another));
    needs("DosWriteQueue", DosWriteQueue(queue, 1, 0, NULL, 0));
    needs("the semaphore posted by the element", DosWaitEventSem(event, 0));
    needs("DosPeekQueue", look(queue, 0, DCWW_NOWAIT, event));
    E(DosPeekQueue, ERROR_QUE_PREV_AT_END, "after the last element", look(queue, element, DCWW_NOWAIT, event));
    E(DosPeekQueue, ERROR_QUE_PREV_AT_END, "after the last element, though it may wait", look(queue, element, DCWW_WAIT, 0));
    E(DosPeekQueue, ERROR_QUE_ELEMENT_NOT_EXIST, "after one that is not there", look(queue, NONE, DCWW_WAIT, 0));
    E(DosReadQueue, ERROR_QUE_ELEMENT_NOT_EXIST, "one that is not there", take(queue, NONE, DCWW_WAIT, 0));

    needs("DosPurgeQueue", DosPurgeQueue(queue));
    needs("DosCreateThread", DosCreateThread(&tid, closes_queue, 0, CREATE_READY, STACK));
    E(DosReadQueue, ERROR_QUE_INVALID_HANDLE, "closed while the call waits", take(queue, 0, DCWW_WAIT, 0));
    DosWaitThread(&tid, DCWW_WAIT);
    E(DosPeekQueue, ERROR_QUE_INVALID_HANDLE, "one that is gone", look(queue, 0, DCWW_WAIT, 0));
    E(DosWriteQueue, ERROR_QUE_INVALID_HANDLE, "one that is gone", DosWriteQueue(queue, 0, 0, NULL, 0));
    E(DosQueryQueue, ERROR_QUE_INVALID_HANDLE, "one that is gone", DosQueryQueue(queue, &size));
    E(DosPurgeQueue, ERROR_QUE_INVALID_HANDLE, "one that is gone", DosPurgeQueue(queue));
    E(DosCloseQueue, ERROR_QUE_INVALID_HANDLE, "one that is gone", DosCloseQueue(queue));
    DosCloseEventSem(event);
    DosCloseEventSem(another);
}
