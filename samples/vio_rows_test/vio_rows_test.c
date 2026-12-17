/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * vio_rows_test.c - a text mode of 50 rows (round nine C1).
 *
 * VioSetMode asks for 80 x 50; VioGetMode then reports 50 rows and a
 * vertical resolution of 400 (8 x 8 cells), and the current font
 * (VioGetFont) is of 8 x 8 cells. Row 0 holds "TOP", row 25 "MIDDLE",
 * row 49 "BOTTOM", each in its own colours; the integration test checks
 * the full-screen window's picture (640 x 400) against its golden.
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
    VIOMODEINFO mode;
    VIOFONTINFO fi;
    BYTE blank[2] = { ' ', 0x07 };
    BYTE top = 0x1F, middle = 0x2E, bottom = 0x4F;
    ULONG n;
    char ch;

    mode.cb = sizeof(mode);
    check("VioGetMode", VioGetMode(&mode, 0) == 0);
    mode.cb = 8;
    mode.col = 80;
    mode.row = 50;
    check("VioSetMode 80 x 50", VioSetMode(&mode, 0) == 0);
    mode.cb = sizeof(mode);
    check("VioGetMode: 50 rows of 8 pels", VioGetMode(&mode, 0) == 0 && mode.row == 50 && mode.vres == 400);
    fi.cb = sizeof(fi);
    fi.type = VGFI_GETCURFONT;
    fi.cxCell = fi.cyCell = 0;
    fi.pbData = 0;
    fi.cbData = 0;
    check("the current font is of 8 x 8 cells", VioGetFont(&fi, 0) == 0 && fi.cyCell == 8 && fi.cbData == 2048);
    print_count("Passed: ", passed);
    print_count("Failed: ", failed);
    /* Then the screen, drawn after the counts so that nothing scrolls it. */
    VioScrollUp(0, 0, 0xFFFF, 0xFFFF, 0xFFFF, blank, 0);
    VioWrtCharStrAtt("TOP", 3, 0, 0, &top, 0);
    VioWrtCharStrAtt("MIDDLE", 6, 25, 0, &middle, 0);
    VioWrtCharStrAtt("BOTTOM", 6, 49, 0, &bottom, 0);
    VioSetCurPos(48, 0, 0);
    {
        /* The cursor hidden (attribute -1), so the picture holds no blink
         * phase. */
        VIOCURSORINFO ci;
        if (VioGetCurType(&ci, 0) == 0) {
            ci.attr = (USHORT)-1;
            VioSetCurType(&ci, 0);
        }
    }
    /* Wait for Enter (or the end of piped input) so the screen can be seen. */
    DosRead(0, &ch, 1, &n);
    return failed;
}
