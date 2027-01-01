/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * vio_kbd_test.c - VIO text calls and the logical keyboard.
 *
 * VIO: VioWrtCharStr / VioWrtNChar / VioReadCharStr (wrapping at the end of
 * a line, stopping at the end of the screen, keeping attributes, row and
 * column errors), VioScrollLf / VioScrollRt and VioScrollUp inside a
 * rectangle (0 lines, limits beyond the screen), VioGetCp, VioPopUp /
 * VioEndPopUp (the screen saved and put back), VioScrLock / VioScrUnLock
 * and VioGetState (the overscan colour is kept and reported), VioPrtSc /
 * VioPrtScToggle refused (the session manager's), VioGetBuf / VioShowBuf (the logical video buffer), the
 * full-screen protocol (VioSavRedrawWait / Undo, VioModeWait / Undo with
 * waiting threads), VioGetFont (ROM fonts of 8 x 8, 8 x 14 and 8 x 16 cells) /
 * VioSetFont (of the screen's cells: 8 x 16, or 8 x 8 / 8 x 14 in modes of
 * more rows, round nine C1).
 * KBD: KbdGetStatus / KbdSetStatus (masks, lengths, the turnaround
 * character), KbdGetCp / KbdSetCp, KbdGetHWID / KbdSetHWID,
 * KbdSetCustXt, KbdSetFgnd, KbdOpen / KbdClose,
 * KbdGetFocus / KbdFreeFocus, KbdSynch, and KbdPeek / KbdCharIn /
 * KbdFlushBuffer on the keys "ab" the test pipes in, then KbdStringIn on
 * the keys that follow ("xz", Backspace, "y", CR; F3, "!", CR; F1, "Q",
 * F3, CR; Del, Ins, "Z", Ins, F3, CR, the function and editing
 * keys (F1, F3, Ins, Del); then "q",
 * Backspace, ";"; then "k" twice, reassigned by ESC[..p the first time): in ASCII mode (the default, with echo) Backspace edits,
 * CR ends the line, echoed to the screen, and F1 / F3 recall the previous
 * line (the template, cchIn on entry), Del skips its next character and
 * Ins toggles insertion; in binary mode every byte is kept,
 * none echoed, until the buffer is full.
 *
 * Each check prints "<name> OK" or "<name> FAILED", then
 * "Passed: n" / "Failed: n".
 */

#define INCL_VIO
#define INCL_KBD
#define INCL_DOS
#include <os2.h>

#ifdef __WATCOMC__
/* Open Watcom declares this one as KbdGetHWId, so its KbdGetHWID macro has
 * no prototype: declare the import it names. */
USHORT _Pascal KBD16GETHWID(PKBDHWID, HKBD);
#define GET_HWID KBD16GETHWID
/* KbdSetHWID: a name without a prototype in its bsesub.h. */
USHORT _Pascal KBD16SETHWID(PKBDHWID, HKBD);
#define SET_HWID KBD16SETHWID
#else
#define GET_HWID KbdGetHWID
#define SET_HWID KbdSetHWID
#endif

/* A translation table for KbdSetCustXt: its format is not read. */
static USHORT xlate_table[64];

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

static int same(const char *a, const char *b, int n)
{
    int i;
    for (i = 0; i < n; i++) if (a[i] != b[i]) return 0;
    return 1;
}

/* The n characters at (row, col), or 0 when the read fails. */
static int read_at(USHORT row, USHORT col, char *buf, USHORT n)
{
    USHORT cb = n;
    return VioReadCharStr(buf, &cb, row, col, 0) == 0 && cb == n;
}

static void vio_checks(void)
{
    VIOMODEINFO mode;
    char buf[16];
    BYTE cell[2];
    BYTE attr = 0x1E;
    USHORT cb, cp, rows, cols;
    BYTE cells[4];
    UCHAR not_locked = 9;
    USHORT opts;

    mode.cb = sizeof(mode);
    VioGetMode(&mode, 0);
    rows = mode.row;
    cols = mode.col;

    check("VioWrtCharStr", VioWrtCharStr("HELLO", 5, 2, 0, 0) == 0);
    check("VioReadCharStr reads it back", read_at(2, 0, buf, 5) && same(buf, "HELLO", 5));
    VioWrtNAttr(&attr, 5, 2, 0, 0);
    VioWrtCharStr("WORLD", 5, 2, 0, 0);
    cb = sizeof(cells);
    VioReadCellStr((PCH)cells, &cb, 2, 0, 0);
    check("VioWrtCharStr keeps the attribute", cells[0] == 'W' && cells[1] == 0x1E);
    VioWrtCharStr("XY", 2, 3, cols - 1, 0);
    check("a string wraps to the next line", read_at(4, 0, buf, 1) && buf[0] == 'Y');
    check("VioWrtNChar", VioWrtNChar((PBYTE)"*", 3, 5, 0, 0) == 0 && read_at(5, 0, buf, 3) && same(buf, "***", 3));
    cb = 10;
    check("a read stops at the end of the screen",
          VioReadCharStr(buf, &cb, rows - 1, cols - 3, 0) == 0 && cb == 3);
    check("a row beyond the screen", VioWrtCharStr("x", 1, rows, 0, 0) == 358);
    check("a column beyond the screen", VioWrtCharStr("x", 1, 0, cols, 0) == 359);

    cell[0] = '.'; cell[1] = 0x07;
    VioWrtCharStr("ABCDE", 5, 6, 0, 0);
    check("VioScrollLf", VioScrollLf(6, 0, 6, 4, 1, cell, 0) == 0 && read_at(6, 0, buf, 5) && same(buf, "BCDE.", 5));
    check("VioScrollRt", VioScrollRt(6, 0, 6, 4, 2, cell, 0) == 0 && read_at(6, 0, buf, 5) && same(buf, "..BCD", 5));
    VioWrtCharStr("abcd", 4, 7, 0, 0);
    VioWrtCharStr("efgh", 4, 8, 0, 0);
    VioScrollUp(7, 1, 8, 2, 1, cell, 0);
    check("VioScrollUp stays inside its columns",
          read_at(7, 0, buf, 4) && same(buf, "afgd", 4) && read_at(8, 0, buf + 4, 4) && same(buf + 4, "e..h", 4));
    VioScrollUp(7, 0, 8, 3, 0, cell, 0);
    check("0 lines scroll nothing", read_at(7, 0, buf, 4) && same(buf, "afgd", 4));
    cell[0] = '#';
    VioScrollUp(10, 0, 0xFFFF, 0xFFFF, 0xFFFF, cell, 0);
    check("limits beyond the screen fill to its end",
          read_at(rows - 1, cols - 1, buf, 1) && buf[0] == '#' && read_at(9, 0, buf + 1, 1) && buf[1] != '#');

    check("VioGetCp", VioGetCp(0, &cp, 0) == 0 && cp != 0);
    check("VioSetCp", VioSetCp(0, 850, 0) == 0 && VioGetCp(0, &cp, 0) == 0 && cp == 850);
    check("VioSetCp refuses an unknown codepage", VioSetCp(0, 12345, 0) == 469);
    VioSetCp(0, 0, 0); /* back to the process codepage */

    {
        /* The logical video buffer: a 16:16 address, used here through the
         * tiling formula (selector >> 3 is the 64 KB tile). Read before the
         * check lines print. */
        ULONG lvb = 0;
        USHORT cb_lvb = 0;
        PBYTE p;
        int got, holds, shown;
        got = VioGetBuf(&lvb, &cb_lvb, 0) == 0 && cb_lvb == rows * cols * 2;
        p = (PBYTE)(((lvb >> 19) << 16) | (lvb & 0xFFFF));
        VioWrtCharStr("LVB?", 4, 12, 0, 0);
        holds = p[12 * cols * 2] == 'L' && p[(12 * cols + 1) * 2] == 'V';
        p[(12 * cols + 3) * 2] = '!';
        shown = VioShowBuf((12 * cols + 3) * 2, 2, 0) == 0 && read_at(12, 0, buf, 4) && same(buf, "LVB!", 4);
        check("VioGetBuf", got);
        check("the buffer follows VIO output", holds);
        check("VioShowBuf", shown);
    }

    VioWrtCharStr("SAVE", 4, 0, 0, 0);
    opts = 1; /* wait, not transparent */
    {
        /* Read the pop-up screen before printing: the check lines go to the
         * screen too. */
        int rc = VioPopUp(&opts, 0);
        int blank = read_at(0, 0, buf, 4) && same(buf, "    ", 4);
        check("VioPopUp", rc == 0);
        check("the pop-up screen starts blank", blank);
    }
    opts = 0; /* without waiting */
    check("a second pop-up is refused", VioPopUp(&opts, 0) == 406);
    VioWrtCharStr("POP!", 4, 0, 0, 0);
    check("VioEndPopUp", VioEndPopUp(0) == 0);
    check("the screen comes back", read_at(0, 0, buf, 4) && same(buf, "SAVE", 4));
    check("VioEndPopUp without a pop-up", VioEndPopUp(0) == 405);

    check("VioScrLock", VioScrLock(1, &not_locked, 0) == 0 && not_locked == 0);
    check("VioScrUnLock", VioScrUnLock(0) == 0);
    check("VioScrUnLock without the lock", VioScrUnLock(0) == 367);

    {
        VIOOVERSCAN overscan;
        VIOINTENSITY intensity;
        overscan.cb = sizeof(overscan); overscan.type = 1;
        intensity.cb = sizeof(intensity); intensity.type = 2;
        check("VioGetState overscan", VioGetState(&overscan, 0) == 0);
        check("VioGetState intensity", VioGetState(&intensity, 0) == 0);
        overscan.color = 3;
        check("VioSetState overscan", VioSetState(&overscan, 0) == 0);
        overscan.color = 0;
        check("VioGetState reports it", VioGetState(&overscan, 0) == 0 && overscan.color == 3);
    }
    /* The session manager's calls: a program gets ERROR_VIO_SMG_ONLY. */
    check("VioPrtSc is the session manager's", VioPrtSc(0) == 402);
    check("VioPrtScToggle is the session manager's", VioPrtScToggle(0) == 402);
}

/* The full-screen protocol: what each waiting thread's call returned
 * (0xFFFF until it returns). */
static volatile USHORT redraw_rc = 0xFFFF, second_rc = 0xFFFF, mode_rc = 0xFFFF;

static VOID APIENTRY redraw_waiter(ULONG arg)
{
    USHORT notify = 0;
    (void)arg;
    redraw_rc = VioSavRedrawWait(VSRWI_SAVEANDREDRAW, &notify, 0);
}

static VOID APIENTRY second_waiter(ULONG arg)
{
    USHORT notify = 0;
    (void)arg;
    second_rc = VioSavRedrawWait(VSRWI_SAVEANDREDRAW, &notify, 0);
}

static VOID APIENTRY mode_waiter(ULONG arg)
{
    USHORT notify = 0;
    (void)arg;
    mode_rc = VioModeWait(VMWR_POPUP, &notify, 0);
}

/* Undo until a thread owns the function (it may not be waiting yet). */
static USHORT undo_when_owned(int mode, USHORT own, USHORT kill)
{
    int i;
    USHORT rc = 0;
    for (i = 0; i < 500; i++) {
        rc = mode ? VioModeUndo(own, kill, 0) : VioSavRedrawUndo(own, kill, 0);
        if (rc != (mode ? 427 : 428)) break;
        DosSleep(10);
    }
    return rc;
}

static void fullscreen_checks(void)
{
    TID t1, t2, t3;
    USHORT notify = 0;

    check("VioSavRedrawUndo without an owner", VioSavRedrawUndo(UNDOI_GETOWNER, UNDOK_ERRORCODE, 0) == 428);
    check("VioModeUndo without an owner", VioModeUndo(UNDOI_GETOWNER, UNDOK_ERRORCODE, 0) == 427);
    check("VioSavRedrawWait refuses a bad indicator", VioSavRedrawWait(2, &notify, 0) == 421);

    DosCreateThread(&t1, redraw_waiter, 0, 0, 16384);
    check("VioSavRedrawUndo takes the function over", undo_when_owned(0, UNDOI_GETOWNER, UNDOK_ERRORCODE) == 0);
    DosWaitThread(&t1, DCWW_WAIT);
    check("the undone wait returns ERROR_VIO_RETURN", redraw_rc == 423);
    DosCreateThread(&t2, second_waiter, 0, 0, 16384);
    DosWaitThread(&t2, DCWW_WAIT);
    check("another thread's wait is refused while owned", second_rc == 422);
    check("the owner releases it", VioSavRedrawUndo(UNDOI_RELEASEOWNER, UNDOK_ERRORCODE, 0) == 0);

    DosCreateThread(&t3, mode_waiter, 0, 0, 16384);
    check("VioModeUndo ending the waiting thread", undo_when_owned(1, UNDOI_RELEASEOWNER, UNDOK_TERMINATE) == 0);
    DosWaitThread(&t3, DCWW_WAIT);
    check("the waiting thread ended in the call", mode_rc == 0xFFFF);
}

static void kbd_checks(void)
{
    KBDINFO info;
    KBDHWID hwid;
    KBDKEYINFO key;
    USHORT cp = 0;
    HKBD h = 0;
    ULONG now = 0;

    info.cb = sizeof(info);
    check("KbdGetStatus", KbdGetStatus(&info, 0) == 0 && info.cb == 10);
    check("the default: ASCII mode, echo on",
          info.fsMask == (KEYBOARD_ECHO_ON | KEYBOARD_ASCII_MODE) && info.chTurnAround == 0x0D);
    info.cb = sizeof(info);
    info.fsMask = KEYBOARD_ECHO_ON | KEYBOARD_ECHO_OFF;
    check("echo on and off together", KbdSetStatus(&info, 0) == 377);
    info.fsMask = KEYBOARD_BINARY_MODE | KEYBOARD_ASCII_MODE;
    check("binary and ASCII together", KbdSetStatus(&info, 0) == 378);
    info.cb = 8;
    info.fsMask = KEYBOARD_ECHO_ON;
    check("a short KBDINFO", KbdSetStatus(&info, 0) == 376);
    info.cb = sizeof(info);
    info.fsMask = KEYBOARD_MODIFY_TURNAROUND;
    info.chTurnAround = 0x1B;
    check("KbdSetStatus turnaround", KbdSetStatus(&info, 0) == 0);
    info.cb = sizeof(info);
    KbdGetStatus(&info, 0);
    check("the turnaround character is kept", info.chTurnAround == 0x1B);

    check("KbdSetCp", KbdSetCp(0, 850, 0) == 0);
    check("KbdGetCp", KbdGetCp(0, &cp, 0) == 0 && cp == 850);
    check("an unknown codepage", KbdSetCp(0, 12345, 0) == 448);

    hwid.cb = sizeof(hwid);
    check("KbdGetHWID", GET_HWID(&hwid, 0) == 0 && hwid.cb == sizeof(hwid));
    check("-> an enhanced keyboard", hwid.idKbd == 0xAB41);
    hwid.cb = sizeof(hwid);
    hwid.idKbd = 0xAB54;
    check("KbdSetHWID", SET_HWID(&hwid, 0) == 0);
    hwid.idKbd = 0;
    check("-> KbdGetHWID reports it", GET_HWID(&hwid, 0) == 0 && hwid.idKbd == 0xAB54);
    hwid.idKbd = 0xAB41;
    SET_HWID(&hwid, 0);
    check("KbdSetCustXt", KbdSetCustXt(xlate_table, 0) == 0);
    check("-> a bad handle", KbdSetCustXt(xlate_table, 77) == 439);
    check("-> KbdSetCp takes it back", KbdSetCp(0, 0, 0) == 0);
    check("KbdSetFgnd", KbdSetFgnd() == 0);

    check("KbdOpen", KbdOpen(&h) == 0 && h != 0);
    check("-> it reads nothing without the keyboard", KbdPeek(&key, h) == 445 && KbdFreeFocus(h) == 445);
    check("KbdGetFocus", KbdGetFocus(IO_WAIT, h) == 0);
    check("-> once only", KbdGetFocus(IO_NOWAIT, 0) == 446);
    check("KbdFreeFocus", KbdFreeFocus(h) == 0);
    check("KbdClose", KbdClose(h) == 0);
    check("a closed handle", KbdClose(h) == 439);
    check("KbdSynch", KbdSynch(IO_WAIT) == 0);
    {
        KBDTRANS t = { 0 };
        t.chScan = 0x1E; /* A */
        check("KbdXlate", KbdXlate(&t, 0) == 0 && t.chChar == 'a' && (t.fbStatus & KBDTRF_FINAL_CHAR_IN));
        t.fsState = KBDSTF_LEFTSHIFT;
        check("KbdXlate with Shift", KbdXlate(&t, 0) == 0 && t.chChar == 'A');
    }

    /* The test pipes in "ab". */
    check("KbdPeek sees the first key", KbdPeek(&key, 0) == 0 && key.chChar == 'a' && (key.fbStatus & 0x40));
    check("KbdPeek leaves it", KbdPeek(&key, 0) == 0 && key.chChar == 'a');
    check("KbdCharIn takes it", KbdCharIn(&key, IO_WAIT, 0) == 0 && key.chChar == 'a');
    DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &now, sizeof(now));
    check("-> its time is now", key.time != 0 && now - key.time < 60000);
    check("then the next key", KbdCharIn(&key, IO_WAIT, 0) == 0 && key.chChar == 'b');
    {
        static const char blank[4] = { ' ', ' ', ' ', ' ' };
        char line[8], scr[4];
        STRINGINBUF sib;
        BYTE space = ' ';
        USHORT rc;
        int shown;
        /* ASCII mode with echo, CR as the turnaround character again. */
        info.cb = sizeof(info);
        info.fsMask = KEYBOARD_ECHO_ON | KEYBOARD_ASCII_MODE | KEYBOARD_MODIFY_TURNAROUND;
        info.chTurnAround = 0x0D;
        KbdSetStatus(&info, 0);
        VioWrtNChar(&space, 80, 20, 0, 0);
        VioSetCurPos(20, 0, 0);
        sib.cb = sizeof(line);
        sib.cchIn = 0;
        /* The screen is read before any result is printed (printing
           writes at the cursor). */
        rc = KbdStringIn(line, &sib, IO_WAIT, 0);
        shown = read_at(20, 0, scr, 4) && same(scr, "xy  ", 4);
        check("KbdStringIn (ASCII)", rc == 0);
        check("-> Backspace edits, CR ends the line", sib.cchIn == 2 && same(line, "xy", 2));
        check("-> echoed", shown);
        /* The line read is the template of the next call (cchIn = 2, "xy"):
           F3 (ESC O R) copies the rest of it, then "!" and CR. */
        VioWrtNChar(&space, 80, 22, 0, 0);
        VioSetCurPos(22, 0, 0);
        rc = KbdStringIn(line, &sib, IO_WAIT, 0);
        shown = read_at(22, 0, scr, 4) && same(scr, "xy! ", 4);
        check("KbdStringIn F3 recalls the template", rc == 0 && sib.cchIn == 3 && same(line, "xy!", 3));
        check("-> the recalled text echoed", shown);
        /* F1 (ESC O P) copies one character, a typed "Q" takes the
           template's next place, F3 (ESC [ 1 3 ~) the rest: "xQ!". */
        VioSetCurPos(22, 0, 0);
        rc = KbdStringIn(line, &sib, IO_WAIT, 0);
        check("KbdStringIn F1 / F3 with a typed character", rc == 0 && sib.cchIn == 3 && same(line, "xQ!", 3));
        /* Del (ESC [ 3 ~) skips the template's "x", Ins (ESC [ 2 ~) inserts
           "Z" before its next place, Ins again, F3 the rest: "ZQ!". */
        VioSetCurPos(22, 0, 0);
        rc = KbdStringIn(line, &sib, IO_WAIT, 0);
        check("KbdStringIn Del / Ins edit the template", rc == 0 && sib.cchIn == 3 && same(line, "ZQ!", 3));
        /* Binary mode: no editing, no echo, until the buffer is full. */
        info.fsMask = KEYBOARD_BINARY_MODE;
        KbdSetStatus(&info, 0);
        VioWrtNChar(&space, 80, 21, 0, 0);
        VioSetCurPos(21, 0, 0);
        sib.cb = 5;
        sib.cchIn = 0;
        rc = KbdStringIn(line, &sib, IO_WAIT, 0);
        shown = !(read_at(21, 0, scr, 4) && same(scr, blank, 4));
        check("KbdStringIn (binary)", rc == 0);
        check("-> every byte, until the buffer is full",
              sib.cchIn == 5 && line[0] == 'q' && line[1] == 0x08 && line[2] == ';');
        /* F1 is the extended key's two bytes. */
        check("-> an extended key as 0x00 and its scan code",
              line[3] == 0 && line[4] == 0x3B);
        check("-> not echoed", !shown);
        info.fsMask = KEYBOARD_ASCII_MODE;
        KbdSetStatus(&info, 0);
    }
    {
        /* ANSI keyboard reassignment: "k" types "OK" until it is given
           back (an empty string). */
        static const char assign[] = "\x1b[\"k\";\"OK\"p";
        static const char unassign[] = "\x1b[107p";
        char a, b;
        VioWrtTTY((PCH)assign, sizeof(assign) - 1, 0);
        a = KbdCharIn(&key, IO_WAIT, 0) == 0 ? key.chChar : 0;
        b = KbdCharIn(&key, IO_WAIT, 0) == 0 ? key.chChar : 0;
        VioWrtTTY((PCH)unassign, sizeof(unassign) - 1, 0);
        check("ESC[\"k\";\"OK\"p: the k key types OK", a == 'O' && b == 'K');
        check("-> given back by ESC[107p", KbdCharIn(&key, IO_WAIT, 0) == 0 && key.chChar == 'k');
    }
    {
        /* Function and cursor keys are extended keys: character 0,
           the BIOS's scan code and the shift state. */
        static const char assign[] = "\x1b[0;68;\"dir\";13p";
        static const char unassign[] = "\x1b[0;68p";
        char typed[5];
        int i;
        check("Shift+F5 (ESC[15;2~)", KbdCharIn(&key, IO_WAIT, 0) == 0 && key.chChar == 0
              && key.chScan == 0x58 && (key.fsState & KBDSTF_LEFTSHIFT) && (key.fbStatus & 0x02));
        check("Ctrl+Left (ESC[1;5D)", KbdCharIn(&key, IO_WAIT, 0) == 0 && key.chChar == 0
              && key.chScan == 0x73 && (key.fsState & KBDSTF_CONTROL));
        check("Del (ESC[3~)", KbdCharIn(&key, IO_WAIT, 0) == 0 && key.chChar == 0 && key.chScan == 0x53);
        /* ESC[0;68;"dir";13p: F10 (ESC[21~) types "dir" and Enter. */
        VioWrtTTY((PCH)assign, sizeof(assign) - 1, 0);
        for (i = 0; i < 4; i++) typed[i] = KbdCharIn(&key, IO_WAIT, 0) == 0 ? key.chChar : 0;
        typed[4] = 0;
        VioWrtTTY((PCH)unassign, sizeof(unassign) - 1, 0);
        check("a reassigned F10 types its string", same(typed, "dir\r", 4));
    }
    check("KbdFlushBuffer", KbdFlushBuffer(0) == 0);
}

/* VIOFONTINFO.pbData: a 16:16 pointer (Open Watcom converts to _Seg16). */
#ifdef __WATCOMC__
#define FONT_PTR(p) ((PVOID16)(p))
#else
#define FONT_PTR(p) OS2_FLAT_TO_16(p)
#endif

static BYTE rom_font[4096], own_font[4096], got_font[4096];

static USHORT font_call(int set, USHORT type, USHORT cx, USHORT cy, PBYTE data, USHORT cb_data, VIOFONTINFO *fi)
{
    fi->cb = sizeof(VIOFONTINFO);
    fi->type = type;
    fi->cxCell = cx;
    fi->cyCell = cy;
    /* Not a ?: expression: Open Watcom converts its _Seg16 result twice. */
    if (data) fi->pbData = FONT_PTR(data);
    else fi->pbData = 0;
    fi->cbData = cb_data;
    return set ? VioSetFont(fi, 0) : VioGetFont(fi, 0);
}

/* Set a text mode of `rows` rows; `vres`, when not 0, its vertical
   resolution (the record's 12 bytes, else its first 8). */
static int set_rows(USHORT rows, USHORT vres)
{
    VIOMODEINFO m;
    m.cb = sizeof(m);
    if (VioGetMode(&m, 0) != 0) return 0;
    m.cb = vres ? 12 : 8;
    m.row = rows;
    m.vres = vres;
    return VioSetMode(&m, 0) == 0;
}

/* The current font's cell height, or 0. */
static USHORT current_cell_h(void)
{
    VIOFONTINFO fi;
    if (font_call(0, VGFI_GETCURFONT, 0, 0, 0, 0, &fi) != 0) return 0;
    return fi.cxCell == 8 && fi.cbData == 256 * fi.cyCell ? fi.cyCell : 0;
}

/* Text modes of more rows (round nine C1): 43 and 50 rows in 8 x 8 cells,
   fonts of that size; a vertical resolution naming 8 x 14 cells; back to
   the first mode, in 8 x 16 cells, a program's font of 8 rows gone. */
static void mode_font_checks(void)
{
    VIOMODEINFO first, m;
    VIOFONTINFO fi;

    first.cb = sizeof(first);
    VioGetMode(&first, 0);
    m.cb = sizeof(m);
    check("50 rows: 8 x 8 cells", set_rows(50, 0) && VioGetMode(&m, 0) == 0 && m.row == 50 && m.vres == 400
          && current_cell_h() == 8);
    font_call(0, VGFI_GETROMFONT, 8, 8, got_font, 2048, &fi);
    check("50 rows: VioSetFont 8x8", font_call(1, VGFI_GETCURFONT, 8, 8, got_font, 2048, &fi) == 0);
    check("50 rows: VioSetFont 8x16 refused", font_call(1, VGFI_GETCURFONT, 8, 16, rom_font, 4096, &fi) == 467);
    check("43 rows: 8 x 8 cells", set_rows(43, 0) && current_cell_h() == 8);
    check("28 rows of vres 392: 8 x 14 cells", set_rows(28, 392) && current_cell_h() == 14);
    first.cb = 8;
    check("the first mode again: 8 x 16 cells", VioSetMode(&first, 0) == 0 && current_cell_h() == 16);
    font_call(0, VGFI_GETCURFONT, 8, 16, got_font, 4096, &fi);
    check("the 8-row font is gone", same((char *)got_font, (char *)rom_font, 4096));
}

static void font_checks(void)
{
    VIOFONTINFO fi;
    USHORT rc;
    int i, lit = 0;

    rc = font_call(0, VGFI_GETROMFONT, 8, 16, rom_font, sizeof(rom_font), &fi);
    for (i = 0; i < 16; i++) lit |= rom_font['A' * 16 + i];
    check("VioGetFont ROM 8x16", rc == 0 && fi.cbData == 4096 && lit != 0);
    rc = font_call(0, VGFI_GETCURFONT, 0, 0, 0, 0, &fi);
    check("VioGetFont current size", rc == 0 && fi.cxCell == 8 && fi.cyCell == 16 && fi.cbData == 4096);
    /* The ROM fonts of other cells (round eight C8): 8 x 8 and 8 x 14. */
    rc = font_call(0, VGFI_GETROMFONT, 8, 8, got_font, sizeof(got_font), &fi);
    for (lit = 0, i = 0; i < 8; i++) lit |= got_font['A' * 8 + i];
    check("VioGetFont ROM 8x8", rc == 0 && fi.cyCell == 8 && fi.cbData == 2048 && lit != 0);
    rc = font_call(0, VGFI_GETROMFONT, 8, 14, got_font, sizeof(got_font), &fi);
    for (lit = 0, i = 0; i < 14; i++) lit |= got_font[0xDB * 14 + i] == 0xFF;
    check("VioGetFont ROM 8x14", rc == 0 && fi.cyCell == 14 && fi.cbData == 3584 && lit != 0);
    check("VioGetFont ROM 8x14 short buffer refused", font_call(0, VGFI_GETROMFONT, 8, 14, got_font, 3000, &fi) == 438);
    check("VioGetFont ROM 8x10 refused", font_call(0, VGFI_GETROMFONT, 8, 10, rom_font, 4096, &fi) == 467);
    check("VioSetFont 8x8 refused", font_call(1, VGFI_GETCURFONT, 8, 8, got_font, 2048, &fi) == 467);
    check("VioSetFont 16x16 refused", font_call(1, VGFI_GETCURFONT, 16, 16, rom_font, 4096, &fi) == 467);
    check("VioSetFont short buffer refused", font_call(1, VGFI_GETCURFONT, 8, 16, rom_font, 100, &fi) == 438);
    /* A font whose 'A' is a full block. */
    for (i = 0; i < 4096; i++) own_font[i] = rom_font[i];
    for (i = 0; i < 16; i++) own_font['A' * 16 + i] = 0xFF;
    rc = font_call(1, VGFI_GETCURFONT, 8, 16, own_font, 4096, &fi);
    font_call(0, VGFI_GETCURFONT, 8, 16, got_font, 4096, &fi);
    check("VioSetFont then current font", rc == 0 && same((char *)got_font, (char *)own_font, 4096));
    rc = font_call(1, VGFI_GETCURFONT, 8, 16, rom_font, 4096, &fi);
    font_call(0, VGFI_GETCURFONT, 8, 16, got_font, 4096, &fi);
    check("VioSetFont restores the ROM font", rc == 0 && same((char *)got_font, (char *)rom_font, 4096));
    mode_font_checks();
}

int main(void)
{
    char num[12];
    int i;

    vio_checks();
    fullscreen_checks();
    font_checks();
    kbd_checks();

    print("Passed: ");
    i = 11; num[i--] = 0;
    if (passed == 0) num[i--] = '0';
    while (passed > 0) { num[i--] = '0' + passed % 10; passed /= 10; }
    print(&num[i + 1]);
    print("\r\nFailed: ");
    i = 11; num[i--] = 0;
    if (failed == 0) num[i--] = '0';
    { int f = failed; while (f > 0) { num[i--] = '0' + f % 10; f /= 10; } }
    print(&num[i + 1]);
    print("\r\n");
    return failed;
}
