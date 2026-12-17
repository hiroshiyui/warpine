/*
 * kbd_layout_test - KbdXlate under the keyboard layout (ADR-0139).
 *
 * The layout comes from CONFIG.SYS (DEVINFO=KBD,layout,file) or from a
 * KEYB in the CMD that started the program. The argument names the layout
 * the test expects (US, GR, FR or SG); each check translates a scan code
 * (set 1) in a shift state with KbdXlate and compares the character, in
 * code page 850 (or 437: the letters used are the same there).
 *
 * Dead keys (ADR-0139 addendum 2026-12-16) take several calls with one
 * record: the dead key's call is incomplete (fsXlate 0) with its state in
 * fsShift, the next key's call gives the accented character; Space gives
 * the accent; a key it does not change gives the accent, incomplete, then
 * the key.
 *
 * Each check prints "<name> OK" or "<name> FAILED", then
 * "kbd_layout_test: done passed/checks".
 */

#define INCL_KBD
#define INCL_DOS
#include <os2.h>

#define SHIFT   0x0002
#define ALT     0x0008
#define ALTGR   0x0800

static ULONG dummy;
static int passed, checks;

static void print(const char *msg)
{
    ULONG len = 0;
    while (msg[len]) len++;
    DosWrite(1, (PVOID)msg, len, &dummy);
}

static void number(int n)
{
    char buf[12];
    int i = sizeof(buf) - 1;
    buf[i] = 0;
    do { buf[--i] = (char)('0' + n % 10); n /= 10; } while (n);
    print(buf + i);
}

/* KbdXlate of scan code `scan` in shift state `state` is `ch`. */
static void xlate(const char *label, UCHAR scan, USHORT state, UCHAR ch)
{
    KBDTRANS t;
    USHORT rc;
    char *p = (char *)&t;
    int i;
    for (i = 0; i < (int)sizeof(t); i++) p[i] = 0;
    t.chScan = scan;
    t.fsState = state;
    rc = KbdXlate(&t, 0);
    checks++;
    print(label);
    if (rc == 0 && (UCHAR)t.chChar == ch) { print(" OK\r\n"); passed++; }
    else                                  { print(" FAILED\r\n"); }
}

/* KbdXlate of the dead key `dead` then of `scan` with one record:
 * the dead key is incomplete without a character, and `scan` gives `ch`
 * (complete), or, when `then` is not 0, `ch` incomplete and then `then`. */
static void xlate_dead(const char *label, UCHAR dead, UCHAR scan, UCHAR ch, UCHAR then)
{
    KBDTRANS t;
    char *p = (char *)&t;
    int i, ok;
    for (i = 0; i < (int)sizeof(t); i++) p[i] = 0;
    t.chScan = dead;
    ok = KbdXlate(&t, 0) == 0 && t.fsXlate == 0 && t.chChar == 0 && t.fsShift != 0;
    t.chScan = scan;
    ok = ok && KbdXlate(&t, 0) == 0 && (UCHAR)t.chChar == ch;
    if (then) {
        ok = ok && t.fsXlate == 0 && KbdXlate(&t, 0) == 0 && (UCHAR)t.chChar == then;
    }
    ok = ok && t.fsXlate == 1 && t.fsShift == 0;
    checks++;
    print(label);
    if (ok) { print(" OK\r\n"); passed++; }
    else    { print(" FAILED\r\n"); }
}

/* xlate_dead with the dead key in shift state `state` (Shift+´ is the
 * caron on a Czech keyboard). */
static void xlate_dead_in(const char *label, UCHAR dead, USHORT state, UCHAR scan, UCHAR ch)
{
    KBDTRANS t;
    char *p = (char *)&t;
    int i, ok;
    for (i = 0; i < (int)sizeof(t); i++) p[i] = 0;
    t.chScan = dead;
    t.fsState = state;
    ok = KbdXlate(&t, 0) == 0 && t.fsXlate == 0 && t.chChar == 0 && t.fsShift != 0;
    t.chScan = scan;
    t.fsState = 0;
    ok = ok && KbdXlate(&t, 0) == 0 && (UCHAR)t.chChar == ch && t.fsXlate == 1 && t.fsShift == 0;
    checks++;
    print(label);
    if (ok) { print(" OK\r\n"); passed++; }
    else    { print(" FAILED\r\n"); }
}

int main(int argc, char **argv)
{
    const char *layout = argc > 1 ? argv[1] : "US";

    xlate("Enter", 0x1C, 0, '\r');
    xlate("Shift+A", 0x1E, SHIFT, (UCHAR)(layout[0] == 'F' ? 'Q' : 'A'));
    if (layout[0] == 'G') {
        xlate("GR: Y and Z swapped (0x15)", 0x15, 0, 'z');
        xlate("GR: Y and Z swapped (0x2C)", 0x2C, 0, 'y');
        xlate("GR: Shift+7 is /", 0x08, SHIFT, '/');
        xlate("GR: AltGr+Q is @", 0x10, ALTGR | ALT, '@');
        xlate("GR: u umlaut", 0x1A, 0, 0x81);
        xlate_dead("GR: dead ^ then e is e circumflex", 0x29, 0x12, 0x88, 0);
        xlate_dead("GR: dead ^ then Space is the ^", 0x29, 0x39, (UCHAR)'^', 0);
        xlate_dead("GR: dead ^ then n is ^ and n", 0x29, 0x31, '^', 'n');
    } else if (layout[0] == 'S' && layout[1] == 'G') {
        xlate("SG: Y and Z swapped (0x15)", 0x15, 0, 'z');
        xlate("SG: u umlaut", 0x1A, 0, 0x81);
        xlate("SG: Shift+u umlaut is e grave", 0x1A, SHIFT, 0x8A);
        xlate("SG: AltGr+2 is @", 0x03, ALTGR | ALT, '@');
    } else if (layout[0] == 'D' && layout[1] == 'K') {
        xlate("DK: ae beside L", 0x27, 0, 0x91);
        xlate("DK: Shift+3 is #", 0x04, SHIFT, '#');
        xlate("DK: AltGr+8 is [", 0x09, ALTGR | ALT, '[');
        xlate_dead("DK: dead acute then e is e acute", 0x0D, 0x12, 0x82, 0);
    } else if (layout[0] == 'B' && layout[1] == 'R') {
        xlate("BR: c cedilla beside L", 0x27, 0, 0x87);
        xlate("BR: the ABNT2 key is /", 0x73, 0, '/');
        xlate("BR: Shift+2 is @", 0x03, SHIFT, '@');
        xlate_dead("BR: dead acute then a is a acute", 0x1A, 0x1E, 0xA0, 0);
    } else if (layout[0] == 'C' && layout[1] == 'Z') {
        /* Round nine C2: a Latin-2 layout, its characters in code page 852. */
        KbdSetCp(0, 852, 0);
        xlate("CZ: e caron on 2", 0x03, 0, 0xD8);
        xlate("CZ: s caron on 3", 0x04, 0, 0xE7);
        xlate("CZ: u ring beside L", 0x27, 0, 0x85);
        xlate_dead("CZ: dead acute then n is n acute", 0x0D, 0x31, 0xE4, 0);
        xlate_dead_in("CZ: dead caron (Shift) then c is c caron", 0x0D, SHIFT, 0x2E, 0x9F);
    } else if (layout[0] == 'P' && layout[1] == 'L') {
        /* Polish programmers' (457): the US keys, AltGr for the letters. */
        KbdSetCp(0, 852, 0);
        xlate("PL457: Y at 0x15", 0x15, 0, 'y');
        xlate("PL457: AltGr+A is a ogonek", 0x1E, ALTGR | ALT, 0xA5);
        xlate("PL457: AltGr+Shift+A is A ogonek", 0x1E, ALTGR | ALT | SHIFT, 0xA4);
    } else if (layout[0] == 'F') {
        xlate("FR: A and Q swapped", 0x10, 0, 'a');
        xlate("FR: e acute on 2", 0x03, 0, 0x82);
        xlate("FR: Shift+2 is 2", 0x03, SHIFT, '2');
        xlate("FR: M beside L", 0x27, 0, 'm');
    } else {
        xlate("US: Y at 0x15", 0x15, 0, 'y');
        xlate("US: Shift+7 is &", 0x08, SHIFT, '&');
    }

    print("kbd_layout_test: ");
    print(layout);
    print(" done ");
    number(passed);
    print("/");
    number(checks);
    print("\r\n");
    return passed == checks ? 0 : 1;
}
