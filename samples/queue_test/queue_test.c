/* SPDX-License-Identifier: GPL-3.0-or-later */
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

/* A reader blocked on a queue another thread closes (ADR-0193 rule 1):
 * it is woken and told the handle is gone, rather than waiting on. */
static HQUEUE closing_q;
static APIRET closed_rc = 1;
static void _System blocked_reader(ULONG arg) {
    REQUESTDATA req;
    ULONG len;
    PVOID ptr;
    BYTE prio;
    (void)arg;
    closed_rc = DosReadQueue(closing_q, &req, &len, &ptr, 0, DCWW_WAIT, &prio, 0);
}

int main(void) {
    HQUEUE hq;
    APIRET rc;
    REQUESTDATA req;
    ULONG len;
    PVOID ptr;
    BYTE priority;
    HEV hev;

    /* DosCreateQueue(PHQUEUE phq, ULONG flAttr, PCSZ pszName) */
    rc = DosCreateQueue(&hq, QUE_FIFO, "\\QUEUES\\TESTQUE");
    printf("DosCreateQueue rc=%lu, hq=%lu\n", rc, hq);

    if (rc == 0) {
        char *msg = "Queue Message";
        /* DosWriteQueue(HQUEUE hq, ULONG ulEvent, ULONG cbBuf, PVOID pbBuf, ULONG ulPriority) */
        rc = DosWriteQueue(hq, 0, strlen(msg) + 1, msg, 0);
        printf("DosWriteQueue rc=%lu\n", rc);

        /* DosReadQueue(HQUEUE hq, PREQUESTDATA pRequest, PULONG pcbBuf, PPVOID ppbuf, 
                        ULONG element, BOOL32 wait, PBYTE ppriority, HEV hsem) */
        rc = DosReadQueue(hq, &req, &len, &ptr, 0, DCWW_WAIT, &priority, 0);
        printf("DosReadQueue rc=%lu, len=%lu, msg='%s'\n", rc, len, (char*)ptr);
        /* The reader gets the writer's own pointer and the writer's
           process id (code review 2026-12-04: a copy, never freed, and
           no pid). */
        {
            PTIB ptib;
            PPIB ppib;
            DosGetInfoBlocks(&ptib, &ppib);
            printf("same pointer: %s\n", ptr == msg ? "yes" : "no");
            printf("writer pid: %s\n", req.pid == ppib->pib_ulpid ? "yes" : "no");
        }
        /* A value passed with a count of 0 comes back as it was. */
        DosWriteQueue(hq, 7, 0, (PVOID)0x12345678, 0);
        rc = DosReadQueue(hq, &req, &len, &ptr, 0, DCWW_WAIT, &priority, 0);
        printf("value passed: %s\n", rc == 0 && len == 0 && ptr == (PVOID)0x12345678 && req.ulData == 7 ? "yes" : "no");

        DosCloseQueue(hq);
    }

    if (DosCreateQueue(&closing_q, QUE_FIFO, "\\QUEUES\\CLOSEWAKE") == 0) {
        TID tid;
        if (DosCreateThread(&tid, blocked_reader, 0, 0, 16384) == 0) {
            DosSleep(200);
            DosCloseQueue(closing_q);
            DosWaitThread(&tid, DCWW_WAIT);
            printf("a closed queue's reader woken: %s\n", closed_rc == 337 ? "ok" : "FAIL");  /* ERROR_QUE_INVALID_HANDLE */
        }
    }

    return 0;
}
