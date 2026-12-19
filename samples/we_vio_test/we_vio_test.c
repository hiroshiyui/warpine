/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_vio_test - VIO, KBD and MOU calls from a WE program (ADR-0180 addendum,
 * part 17): os2/sub.h's calls with their arguments in WE's order, the
 * Pascal stack slots the subsystems read. VioGetMode with the 64-bit
 * VIOMODEINFO, cells written and read back, the cursor, VioWrtTTY from
 * memory above 4 GB (ADR-0187) and every pointer in the reservation area
 * (ADR-0213), KbdGetStatus, KbdCharIn, the mouse. Each check prints
 * an ok / FAIL line through DosWrite, then "done N/M". */
#define INCL_DOS
#include <os2.h>
#include <string.h>

static int passed, total;

static void say(const char *s)
{
    ULONG n;
    DosWrite(1, (PVOID)s, strlen(s), &n);
}

static void check(const char *what, int ok)
{
    total++;
    if (ok) passed++;
    say("we_vio_test: ");
    say(what);
    say(ok ? ": ok\n" : ": FAIL\n");
}

int main(void)
{
    VIOMODEINFO mode;
    BYTE attr = 0x1F;
    CHAR cells[16];
    USHORT cb = sizeof(cells), row = 0, col = 0, buttons = 0;
    KBDINFO kbd;
    HMOU hmou = 0;
    PVOID high = 0;
    APIRET16 rc;

    memset(&mode, 0, sizeof(mode));
    mode.cb = sizeof(mode);
    check("VIOMODEINFO is 38 bytes", sizeof(VIOMODEINFO) == 38);
    check("VioGetMode with the 64-bit VIOMODEINFO",
          VioGetMode(&mode, 0) == NO_ERROR && mode.cb == sizeof(mode) && mode.col >= 80 && mode.row >= 25);
    /* Written and read back before anything is printed (the lines this
     * program prints go to the same screen). */
    {
        APIRET16 wrote = VioWrtCharStrAtt("WE vio", 6, 2, 3, &attr, 0);
        APIRET16 read = VioReadCellStr(cells, &cb, 2, 3, 0);
        check("VioWrtCharStrAtt", wrote == NO_ERROR);
        check("VioReadCellStr gives the cells back",
              read == NO_ERROR && cb == 16 && cells[0] == 'W' && (BYTE)cells[1] == 0x1F
              && cells[2] == 'E' && cells[8] == 'i' && cells[10] == 'o');
    }
    check("VioSetCurPos / VioGetCurPos", VioSetCurPos(5, 7, 0) == NO_ERROR && VioGetCurPos(&row, &col, 0) == NO_ERROR
          && row == 5 && col == 7);
    if (DosAllocMem(&high, 0x1000, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_ANY) == NO_ERROR) {
        memcpy(high, "tty from above 4 GB\r\n", 21);
        check("VioWrtTTY from above 4 GB", (ULONG_PTR)high >= 0x100000000UL && VioWrtTTY((PCCH)high, 21, 0) == NO_ERROR);
        DosFreeMem(high);
    } else {
        check("VioWrtTTY from above 4 GB", 0);
    }
    /* Memory asked for in the reservation area (ADR-0213 addendum
     * 2026-12-20): every pointer of a call there, as long as the call
     * reads or writes through it. */
    {
        PBYTE area = 0;
        if (DosAllocMem((PPVOID)&area, 0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE | WRP_OBJ_AREA) == NO_ERROR
            && (ULONG_PTR)area >= 0x8000000000UL) {
            PVIOMODEINFO pmode = (PVIOMODEINFO)area;
            PUSHORT pcb = (PUSHORT)(area + 0x100), prow = (PUSHORT)(area + 0x110), pcol = (PUSHORT)(area + 0x120);
            PBYTE pattr = area + 0x130, text = area + 0x200, back = area + 0x300;
            PKBDINFO pkbd = (PKBDINFO)(area + 0x400);
            PUSHORT state = (PUSHORT)(area + 0x500);

            memset(pmode, 0, sizeof(*pmode));
            pmode->cb = sizeof(*pmode);
            check("VioGetMode's VIOMODEINFO in the area",
                  VioGetMode(pmode, 0) == NO_ERROR && pmode->col == mode.col && pmode->row == mode.row);
            memcpy(text, "area", 4);
            *pattr = 0x2E;
            *pcb = 8;
            check("VioWrtCharStrAtt and VioReadCellStr with everything in the area",
                  VioWrtCharStrAtt((PCCH)text, 4, 3, 5, pattr, 0) == NO_ERROR
                  && VioReadCellStr((PCH)back, pcb, 3, 5, 0) == NO_ERROR && *pcb == 8
                  && back[0] == 'a' && back[1] == 0x2E && back[6] == 'a' && back[7] == 0x2E && back[8] == 0);
            /* The count below 4 GB and the cells in the area, and the other way round. */
            cb = 4;
            memset(back, 0, 16);
            check("VioReadCharStr with its count below 4 GB and its buffer in the area",
                  VioReadCharStr((PCH)back, &cb, 3, 5, 0) == NO_ERROR && cb == 4 && !memcmp(back, "area", 4) && back[4] == 0);
            *pcb = 4;
            memset(cells, 0, sizeof(cells));
            check("VioReadCharStr with its count in the area and its buffer below 4 GB",
                  VioReadCharStr(cells, pcb, 3, 5, 0) == NO_ERROR && *pcb == 4 && !memcmp(cells, "area", 4));
            check("VioSetCurPos / VioGetCurPos into the area",
                  VioSetCurPos(6, 9, 0) == NO_ERROR && VioGetCurPos(prow, pcol, 0) == NO_ERROR && *prow == 6 && *pcol == 9);
            memcpy(text, "tty from the area\r\n", 19);
            check("VioWrtTTY from the area", VioWrtTTY((PCCH)text, 19, 0) == NO_ERROR);
            memset(pkbd, 0, sizeof(*pkbd));
            pkbd->cb = sizeof(*pkbd);
            check("KbdGetStatus into the area", KbdGetStatus(pkbd, 0) == NO_ERROR && pkbd->cb == sizeof(*pkbd) && pkbd->fsMask != 0);
            /* A request as long as its own cb: the overscan colour (type 1). */
            state[0] = 6; state[1] = 1; state[2] = 0xFFFF;
            check("VioGetState's request in the area", VioGetState(state, 0) == NO_ERROR && state[2] != 0xFFFF);
            /* A place for an answer that is no memory fails the call, as
             * does a page the program may not write. */
            *pcol = 77;
            check("an answer into the area where no memory is fails the call",
                  VioGetCurPos((PUSHORT)(area + 0x100000), pcol, 0) != NO_ERROR && *pcol == 77);
            memcpy(area + 0x1000, "read", 4);
            check("an answer into a read-only page of the area fails the call",
                  DosSetMem(area + 0x1000, 0x1000, PAG_READ) == NO_ERROR
                  && VioGetCurPos((PUSHORT)(area + 0x1000), pcol, 0) != NO_ERROR);
            *pcb = 4;
            memset(back, 0, 8);
            check("a call reads from a read-only page of the area",
                  VioWrtCharStr((PCCH)(area + 0x1000), 4, 4, 0, 0) == NO_ERROR
                  && VioReadCharStr((PCH)back, pcb, 4, 0, 0) == NO_ERROR && !memcmp(back, "read", 4));
            DosFreeMem(area);
        } else {
            check("memory in the reservation area", 0);
        }
    }
    memset(&kbd, 0, sizeof(kbd));
    kbd.cb = sizeof(kbd);
    check("KbdGetStatus", KbdGetStatus(&kbd, 0) == NO_ERROR && kbd.cb == sizeof(kbd));
    {
        KBDKEYINFO key;
        memset(&key, 0xAA, sizeof(key));
        check("KbdCharIn without waiting", KbdCharIn(&key, IO_NOWAIT, 0) == NO_ERROR);
    }
    rc = MouOpen(NULL, &hmou);
    check("MouOpen and MouGetNumButtons",
          rc == NO_ERROR ? MouGetNumButtons(&buttons, hmou) == NO_ERROR && buttons >= 1 && MouClose(hmou) == NO_ERROR : 1);
    {
        char line[48] = "we_vio_test: done ";
        char *p = line + strlen(line);
        *p++ = (char)('0' + passed / 10); *p++ = (char)('0' + passed % 10); *p++ = '/';
        *p++ = (char)('0' + total / 10); *p++ = (char)('0' + total % 10); *p++ = '\n'; *p = 0;
        say(line);
    }
    return passed == total ? 0 : 1;
}
