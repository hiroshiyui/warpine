/*
 * ne_vio_test.c — 16-bit VIO and KBD calls from a 16-bit OS/2 program
 * built with Open Watcom's 16-bit C runtime (wcl -bt=os2).
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * The 16-bit VIOCALLS / KBDCALLS run Warpine's VIO / KBD code with their
 * arguments widened (ne_sub16.rs). Checks: VioGetMode, VioSetCurPos /
 * VioGetCurPos, VioWrtCharStrAtt read back with VioReadCellStr,
 * VioWrtNChar, VioScrollUp clearing a row, KbdGetStatus, and KbdCharIn
 * reading the key the test pipes in ("k"). Output lines are
 * "ne_vio_test: <check>: ok" (or FAIL); the exit code is the failures.
 */
#define INCL_VIO
#define INCL_KBD
#include <os2.h>
#include <stdio.h>
#include <string.h>

static int checks, failures;

static void check( const char *what, long got, long want )
{
    checks++;
    if( got == want ) {
        printf( "ne_vio_test: %s: ok\n", what );
    } else {
        failures++;
        printf( "ne_vio_test: %s: FAIL got %ld want %ld\n", what, got, want );
    }
}

int main( void )
{
    VIOMODEINFO mode;
    USHORT      row = 0, col = 0, len;
    BYTE        attr = 0x1E;
    BYTE        cells[16];
    BYTE        blank[2] = { ' ', 0x07 };
    KBDINFO     ki;
    KBDKEYINFO  key;

    mode.cb = sizeof( mode );
    check( "VioGetMode", VioGetMode( &mode, 0 ), 0 );
    check( "-> 80 columns", mode.col, 80 );
    {
        /* Read the position back before printf moves the cursor. */
        USHORT set = VioSetCurPos( 5, 10, 0 );
        USHORT got = VioGetCurPos( &row, &col, 0 );
        check( "VioSetCurPos(5, 10)", set, 0 );
        check( "VioGetCurPos", got, 0 );
    }
    check( "-> row 5", row, 5 );
    check( "-> column 10", col, 10 );
    check( "VioWrtCharStrAtt", VioWrtCharStrAtt( "Warp", 4, 7, 2, &attr, 0 ), 0 );
    len = sizeof( cells );
    check( "VioReadCellStr", VioReadCellStr( cells, &len, 7, 2, 0 ), 0 );
    check( "-> the characters", memcmp( cells, "W\x1E" "a\x1E" "r\x1E" "p\x1E", 8 ), 0 );
    check( "VioWrtNChar", VioWrtNChar( "*", 3, 8, 0, 0 ), 0 );
    len = 6;
    VioReadCellStr( cells, &len, 8, 0, 0 );
    check( "-> three stars", cells[0] == '*' && cells[2] == '*' && cells[4] == '*', 1 );
    check( "VioScrollUp one row", VioScrollUp( 8, 0, 8, 79, 1, blank, 0 ), 0 );
    len = 2;
    VioReadCellStr( cells, &len, 8, 0, 0 );
    check( "-> the row is blank", cells[0], ' ' );
    ki.cb = sizeof( ki );
    check( "KbdGetStatus", KbdGetStatus( &ki, 0 ), 0 );
    check( "KbdCharIn (the piped key)", KbdCharIn( &key, IO_WAIT, 0 ), 0 );
    check( "-> 'k'", key.chChar, 'k' );
    printf( "ne_vio_test: done %d/%d\n", checks - failures, checks );
    return failures;
}
