/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * vio_palette_test.c - what VioSetState and VioSetCp do to the screen.
 *
 * Palette register 1 set to bright red (EGA 0x24), then read back; blink
 * mode (VIOINTENSITY 0); row 0 "RED" in attribute 0x1F (background 1),
 * row 1 "BLINK" in 0x9F (blinking, background 1 rather than bright 9);
 * row 2 the byte 0x9B, then VioSetCp(850) (CP437's cent sign becomes
 * CP850's o-slash; the byte stays). The integration test checks the
 * colours in the full-screen window's picture.
 *
 * Each check prints "<name> OK" or "<name> FAILED", then
 * "Passed: n" / "Failed: n".
 */

#define INCL_VIO
#define INCL_DOS
#include <os2.h>

static ULONG dummy;
static int passed, failed;

static void print(const char *msg)
{
    ULONG len = 0;
    while (msg[len]) len++;
    DosWrite(1, (PVOID)msg, len, &dummy);
}

static void check(const char *label, int pass)
{
    print(label);
    if (pass) { print(" OK\r\n"); passed++; }
    else      { print(" FAILED\r\n"); failed++; }
}

static void print_count(const char *label, int n)
{
    char num[12];
    int i = 11;
    num[i--] = 0;
    if (n == 0) num[i--] = '0';
    while (n > 0) { num[i--] = (char)('0' + n % 10); n /= 10; }
    print(label);
    print(&num[i + 1]);
    print("\r\n");
}

int main(void)
{
    USHORT pal[4] = { 8, 0, 1, 0x24 };   /* VIOPALSTATE: register 1 */
    USHORT got[4] = { 8, 0, 1, 0 };
    USHORT blink[3] = { 6, 2, 0 };       /* VIOINTENSITY: blink */
    BYTE blank[2] = { ' ', 0x07 };
    BYTE red = 0x1F, blinking = 0x9F, grey = 0x07;
    char cent = (char)0x9B, cell[2];
    USHORT len = 2;
    ULONG n;
    char ch;

    /* CP437 to start with, whatever the host's locale made it. */
    check("VioSetCp 437", VioSetCp(0, 437, 0) == 0);
    VioScrollUp(0, 0, 0xFFFF, 0xFFFF, 0xFFFF, blank, 0);
    VioWrtCharStrAtt("RED", 3, 0, 0, &red, 0);
    VioWrtCharStrAtt("BLINK", 5, 1, 0, &blinking, 0);
    VioWrtCharStrAtt(&cent, 1, 2, 0, &grey, 0);
    VioSetCurPos(4, 0, 0);
    check("VioSetState palette register 1", VioSetState(pal, 0) == 0);
    check("VioGetState reads it back", VioGetState(got, 0) == 0 && got[3] == 0x24);
    check("VioSetState blink", VioSetState(blink, 0) == 0);
    check("VioSetCp 850", VioSetCp(0, 850, 0) == 0);
    check("the cell keeps its byte", VioReadCellStr(cell, &len, 2, 0, 0) == 0 && (BYTE)cell[0] == 0x9B);
    print_count("Passed: ", passed);
    print_count("Failed: ", failed);
    /* Wait for Enter (or the end of piped input) so the screen can be seen. */
    DosRead(0, &ch, 1, &n);
    return failed;
}
