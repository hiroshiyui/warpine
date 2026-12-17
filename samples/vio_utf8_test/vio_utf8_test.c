/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * vio_utf8_test.c — VIO in codepage 1208 (UTF-8), for a program run with
 * WARPINE_CODEPAGE=1208 (ADR-0184, Warpine's own: OS/2 has no UTF-8
 * process codepage).
 *
 * Tests:
 *  1. DosQueryCp lists 1208 first; DosSetProcessCp(1208) is accepted
 *  2. VioWrtCharStrAtt of "a日é": one cell a character, 日 over two cells
 *     (VioCheckCharType 0, 2, 3, 0)
 *  3. VioReadCharStr gives the characters back in UTF-8
 *  4. VioWrtCellStr of → spread over three (byte, attribute) pairs fills one
 *     cell; VioReadCellStr gives its three bytes with the attribute
 *  5. A screen (the picture the integration test checks): 漢字 UTF-8 by
 *     VioWrtCharStrAtt on row 0, → é by VioWrtTTY with a character's bytes
 *     split over two calls on row 1
 *
 * With the argument "keys" it reads the keyboard instead (ADR-0184 step 3),
 * the test typing अ, then 日é, Backspace, x and Enter:
 *  6. KbdCharIn gives अ's three bytes (E0 A4 85) as three key packets, the
 *     first not taken for an extended key's 0xE0
 *  7. KbdStringIn edits by character: Backspace takes é back whole
 */

#define INCL_DOS
#define INCL_DOSNLS
#define INCL_VIO
#define INCL_KBD
#include <os2.h>
#include <string.h>

#ifdef __WATCOMC__
USHORT _Pascal Vio16CheckCharType(PUSHORT pType, USHORT usRow, USHORT usCol, HVIO hvio);
#define VioCheckCharType Vio16CheckCharType
#endif   /* the SDK's os2.h declares VioCheckCharType */

#define CP_UTF8 1208

static ULONG dummy;

static void print(const char *msg) {
    DosWrite(1, (PVOID)msg, strlen(msg), &dummy);
}

static void print_num(ULONG val) {
    char buf[12];
    int i = 11;
    buf[i--] = 0;
    if (val == 0) { buf[i--] = '0'; }
    else { while (val > 0) { buf[i--] = '0' + (val % 10); val /= 10; } }
    print(&buf[i + 1]);
}

static void check(const char *label, int pass, int *passed, int *failed) {
    print("  ");
    print(label);
    if (pass) { print(" OK\r\n"); (*passed)++; }
    else       { print(" FAILED\r\n"); (*failed)++; }
}

static int keys_test(void) {
    int passed = 0, failed = 0;
    static const BYTE a_dev[] = { 0xE0, 0xA4, 0x85 };
    static const char ri_x[] = { (char)0xE6, (char)0x97, (char)0xA5, 'x' };
    KBDKEYINFO key;
    STRINGINBUF len;
    char line[32];
    int i, ok = 1;

    print("=== UTF-8 keys ===\r\n");
    print("Test 6: KbdCharIn\r\n");
    for (i = 0; i < 3; i++) {
        memset(&key, 0, sizeof(key));
        if (KbdCharIn(&key, IO_WAIT, 0) != 0 || key.chChar != a_dev[i] || (key.fbStatus & 0x02) != 0) ok = 0;
    }
    check("a character's UTF-8 bytes come as key packets", ok, &passed, &failed);

    print("Test 7: KbdStringIn\r\n");
    memset(line, 0, sizeof(line));
    len.cb = sizeof(line);
    len.cchIn = 0;
    check("KbdStringIn returns 0", KbdStringIn((PCH)line, &len, IO_WAIT, 0) == 0, &passed, &failed);
    check("Backspace takes a whole character back",
          len.cchIn == sizeof(ri_x) && memcmp(line, ri_x, sizeof(ri_x)) == 0, &passed, &failed);

    print("\r\nPassed: "); print_num(passed); print("\r\n");
    print("Failed: "); print_num(failed); print("\r\n");
    return failed;
}

int main(int argc, char **argv) {
    int passed = 0, failed = 0;
    APIRET rc;
    ULONG cpList[4];
    ULONG cpSize;
    static const char a_ri_e[] = { 'a', (char)0xE6, (char)0x97, (char)0xA5, (char)0xC3, (char)0xA9 };
    static const BYTE arrow_cells[] = { 0xE2, 0x1E, 0x86, 0x1E, 0x92, 0x1E };
    BYTE attr = 0x07;
    BYTE blank[2] = { ' ', 0x07 };
    USHORT types[4];
    APIRET type_rc[4];
    char chars[16];
    USHORT cb_chars;
    BYTE cells[16];
    USHORT cb_cells;
    APIRET wrt_rc, read_rc, cell_wrt_rc, cell_read_rc;
    int col;

    if (argc > 1 && strcmp(argv[1], "keys") == 0) {
        DosExit(EXIT_PROCESS, keys_test() > 0 ? 1 : 0);
    }

    /* Do the screen work first: DosWrite to the screen scrolls it. */
    VioScrollUp(0, 0, 0xFFFF, 0xFFFF, 0xFFFF, blank, 0);
    wrt_rc = VioWrtCharStrAtt((PCH)a_ri_e, sizeof(a_ri_e), 2, 0, &attr, 0);
    for (col = 0; col < 4; col++) {
        types[col] = 0xFF;
        type_rc[col] = VioCheckCharType(&types[col], 2, (USHORT)col, 0);
    }
    memset(chars, 0, sizeof(chars));
    cb_chars = 7;   /* 'a', 日 (3), é (2), and the blank after them */
    read_rc = VioReadCharStr((PCH)chars, &cb_chars, 2, 0, 0);
    cell_wrt_rc = VioWrtCellStr((PCH)arrow_cells, sizeof(arrow_cells), 3, 0, 0);
    memset(cells, 0, sizeof(cells));
    cb_cells = 8;   /* → (3 pairs) and the blank after it (1 pair) */
    cell_read_rc = VioReadCellStr((PCH)cells, &cb_cells, 3, 0, 0);

    VioSetCurPos(5, 0, 0);
    print("=== VIO in UTF-8 Test ===\r\n");

    print("Test 1: DosQueryCp, DosSetProcessCp(1208)\r\n");
    memset(cpList, 0, sizeof(cpList));
    cpSize = 0;
    rc = DosQueryCp(sizeof(cpList), cpList, &cpSize);
    print("  codepage="); print_num(cpList[0]); print("\r\n");
    check("DosQueryCp lists 1208 first", rc == 0 && cpList[0] == CP_UTF8, &passed, &failed);
    check("DosSetProcessCp(1208) returns 0", DosSetProcessCp(CP_UTF8) == 0, &passed, &failed);

    print("Test 2: VioWrtCharStrAtt of a, a wide and an accented character\r\n");
    check("VioWrtCharStrAtt returns 0", wrt_rc == 0, &passed, &failed);
    print("  types="); for (col = 0; col < 4; col++) { print_num(types[col]); print(" "); } print("\r\n");
    check("VioCheckCharType returns 0", type_rc[0] == 0 && type_rc[1] == 0 && type_rc[2] == 0 && type_rc[3] == 0,
          &passed, &failed);
    check("the wide character takes two cells (0 2 3 0)",
          types[0] == 0 && types[1] == 2 && types[2] == 3 && types[3] == 0, &passed, &failed);

    print("Test 3: VioReadCharStr\r\n");
    check("VioReadCharStr returns 0", read_rc == 0, &passed, &failed);
    check("the characters come back in UTF-8",
          cb_chars == 7 && memcmp(chars, a_ri_e, sizeof(a_ri_e)) == 0 && chars[6] == ' ', &passed, &failed);

    print("Test 4: VioWrtCellStr, VioReadCellStr\r\n");
    check("VioWrtCellStr returns 0", cell_wrt_rc == 0, &passed, &failed);
    check("VioReadCellStr returns 0", cell_read_rc == 0, &passed, &failed);
    check("one cell's character comes back as its three bytes",
          cb_cells == 8 && memcmp(cells, arrow_cells, sizeof(arrow_cells)) == 0 && cells[6] == ' ', &passed, &failed);

    /* Test 5: the screen the integration test looks at. */
    {
        static const char row0[] = { (char)0xE6, (char)0xBC, (char)0xA2, (char)0xE5, (char)0xAD, (char)0x97,
                                     ' ', 'U', 'T', 'F', '-', '8' };
        static const char tty0[] = { (char)0xE2, (char)0x86 };
        static const char tty1[] = { (char)0x92, ' ', (char)0xC3, (char)0xA9 };
        BYTE white = 0x0F;
        APIRET r1, r2, r3, r4;
        r1 = VioScrollUp(0, 0, 0xFFFF, 0xFFFF, 0xFFFF, blank, 0);
        r2 = VioWrtCharStrAtt((PCH)row0, sizeof(row0), 0, 0, &white, 0);
        VioSetCurPos(1, 0, 0);
        r3 = VioWrtTTY((PCH)tty0, sizeof(tty0), 0);
        r4 = VioWrtTTY((PCH)tty1, sizeof(tty1), 0);
        VioSetCurPos(3, 0, 0);
        print("Test 5: a UTF-8 screen\r\n");
        check("VioScrollUp clears the screen", r1 == 0, &passed, &failed);
        check("VioWrtCharStrAtt of UTF-8 returns 0", r2 == 0, &passed, &failed);
        check("VioWrtTTY of split UTF-8 returns 0", r3 == 0 && r4 == 0, &passed, &failed);
    }

    print("Passed: "); print_num(passed); print("\r\n");
    print("Failed: "); print_num(failed); print("\r\n");
    if (failed == 0) print("All tests PASSED!\r\n");
    else             print("Some tests FAILED!\r\n");
    {
        /* Keep the screen up for the picture (the end of input ends it). */
        ULONG bytesRead;
        char ch;
        print("Press ENTER to exit...\r\n");
        {
            /* The cursor hidden (attribute -1), so the picture holds no blink
             * phase. */
            VIOCURSORINFO ci;
            if (VioGetCurType(&ci, 0) == 0) {
                ci.attr = (USHORT)-1;
                VioSetCurType(&ci, 0);
            }
        }
        DosRead(0, &ch, 1, &bytesRead);
    }
    DosExit(EXIT_PROCESS, failed > 0 ? 1 : 0);
    return 0;
}
