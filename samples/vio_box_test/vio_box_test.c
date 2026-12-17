/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * vio_box_test.c - code page 437's box-drawing, block and shade
 * characters on the screen (ADR-0178 and its addendum).
 *
 * Rows 1 to 5: four frames five cells square, side by side - double
 * lines with their crossing (╔═╦═╗ … ╬), single lines (┌─┬─┐ … ┼),
 * double across and single down (╒═╤═╕ … ╪), single across and double
 * down (╓─╥─╖ … ╫). Row 7: the blocks and shades (█ ▀ ▄ ▌ ▐ ░ ▒ ▓).
 * Each row is read back with VioReadCharStr. The integration test
 * compares the window's picture with goldens at 1x (Unifont) and at
 * 1.5x (IBM Plex Mono, the frames drawn as shapes); the program then
 * waits for its session to close.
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

/* The frames, five rows of four five-cell frames with a blank between. */
static const unsigned char frames[5][24] = {
    { 0xC9,0xCD,0xCB,0xCD,0xBB,' ', 0xDA,0xC4,0xC2,0xC4,0xBF,' ', 0xD5,0xCD,0xD1,0xCD,0xB8,' ', 0xD6,0xC4,0xD2,0xC4,0xB7,' ' },
    { 0xBA,' ', 0xBA,' ', 0xBA,' ', 0xB3,' ', 0xB3,' ', 0xB3,' ', 0xB3,' ', 0xB3,' ', 0xB3,' ', 0xBA,' ', 0xBA,' ', 0xBA,' ' },
    { 0xCC,0xCD,0xCE,0xCD,0xB9,' ', 0xC3,0xC4,0xC5,0xC4,0xB4,' ', 0xC6,0xCD,0xD8,0xCD,0xB5,' ', 0xC7,0xC4,0xD7,0xC4,0xB6,' ' },
    { 0xBA,' ', 0xBA,' ', 0xBA,' ', 0xB3,' ', 0xB3,' ', 0xB3,' ', 0xB3,' ', 0xB3,' ', 0xB3,' ', 0xBA,' ', 0xBA,' ', 0xBA,' ' },
    { 0xC8,0xCD,0xCA,0xCD,0xBC,' ', 0xC0,0xC4,0xC1,0xC4,0xD9,' ', 0xD4,0xCD,0xCF,0xCD,0xBE,' ', 0xD3,0xC4,0xD0,0xC4,0xBD,' ' },
};

/* Row 7: blocks and shades, each twice. */
static const unsigned char blocks[16] = {
    0xDB,0xDB, 0xDF,0xDF, 0xDC,0xDC, 0xDD,0xDD, 0xDE,0xDE, 0xB0,0xB0, 0xB1,0xB1, 0xB2,0xB2
};

static int same(const unsigned char *a, const unsigned char *b, int n)
{
    int i;
    for (i = 0; i < n; i++) if (a[i] != b[i]) return 0;
    return 1;
}

int main(void)
{
    unsigned char back[24];
    USHORT len;
    int r;

    VioScrollUp(0, 0, 0xFFFF, 0xFFFF, 0xFFFF, (PBYTE)"\x20\x07", 0);
    for (r = 0; r < 5; r++)
        VioWrtCharStr((PCH)frames[r], sizeof frames[r], (USHORT)(1 + r), 2, 0);
    VioWrtCharStr((PCH)blocks, sizeof blocks, 7, 2, 0);
    /* The report below the drawing. */
    VioSetCurPos(10, 0, 0);

    for (r = 0; r < 5; r++) {
        len = sizeof back;
        VioReadCharStr((PCH)back, &len, (USHORT)(1 + r), 2, 0);
        check(r == 0 ? "frames row 1" : r == 1 ? "frames row 2" : r == 2 ? "frames row 3"
              : r == 3 ? "frames row 4" : "frames row 5",
              len == sizeof back && same(back, frames[r], sizeof back));
    }
    len = sizeof blocks;
    VioReadCharStr((PCH)back, &len, 7, 2, 0);
    check("blocks and shades", len == sizeof blocks && same(back, blocks, sizeof blocks));

    print_count("Passed: ", passed);
    print_count("Failed: ", failed);
    /* Stay up for the window's picture, the cursor hidden (attribute -1)
     * so the picture holds no blink phase; the session's end stops it. */
    {
        VIOCURSORINFO ci;
        if (VioGetCurType(&ci, 0) == 0) {
            ci.attr = (USHORT)-1;
            VioSetCurType(&ci, 0);
        }
    }
    DosSleep(60000);
    return failed ? 1 : 0;
}
