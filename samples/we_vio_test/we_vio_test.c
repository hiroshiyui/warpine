/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_vio_test - VIO, KBD and MOU calls from a WE program (ADR-0180 addendum,
 * part 17): os2/sub.h's calls with their arguments in WE's order, the
 * Pascal stack slots the subsystems read. VioGetMode with the 64-bit
 * VIOMODEINFO, cells written and read back, the cursor, VioWrtTTY from
 * memory above 4 GB (ADR-0187), KbdGetStatus, KbdCharIn, the mouse. Each check prints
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
