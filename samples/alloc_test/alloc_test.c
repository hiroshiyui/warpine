/* SPDX-License-Identifier: GPL-3.0-or-later */
#define INCL_DOS
#include <os2.h>

/* A second thread's TIB and stack come from the allocator, as the
 * program's own blocks do (thread 1's are in the system area): DosFreeMem
 * must refuse the TIB (ADR-0193 rule 3), and the thread goes on. */
static APIRET tib_rc = 1;
static void _System tib_thread(ULONG arg) {
    PTIB ptib;
    PPIB ppib;
    (void)arg;
    DosGetInfoBlocks(&ptib, &ppib);
    tib_rc = DosFreeMem(ptib);
}

int main(void) {
    PVOID pBuffer;
    APIRET rc;
    ULONG written;
    char *msg = "Data in allocated memory\r\n";
    char *buf;
    int i;

    rc = DosAllocMem(&pBuffer, 4096, 0x00000010 | 0x00000001 | 0x00000002); // PAG_COMMIT | PAG_READ | PAG_WRITE
    if (rc != 0) {
        DosWrite(1, "Alloc failed\r\n", 14, &written);
        DosExit(1, 1);
    }

    DosWrite(1, "Alloc succeeded\r\n", 17, &written);

    // Test writing to the memory
    buf = (char*)pBuffer;
    for (i = 0; i < 26; i++) {
        buf[i] = msg[i];
    }
    
    DosWrite(1, pBuffer, 26, &written);

    rc = DosFreeMem(pBuffer);
    if (rc == 0) {
        DosWrite(1, "Free succeeded\r\n", 16, &written);
    }

    {
        TID tid;
        rc = DosCreateThread(&tid, tib_thread, 0, 0, 16384);
        if (rc == 0) DosWaitThread(&tid, DCWW_WAIT);
        if (rc == 0 && tib_rc == 487) {   /* ERROR_INVALID_ADDRESS */
            DosWrite(1, "TIB free refused: ok\r\n", 23, &written);
        } else {
            DosWrite(1, "TIB free refused: FAIL\r\n", 25, &written);
        }
    }

    DosExit(1, 0);
    return 0;
}
