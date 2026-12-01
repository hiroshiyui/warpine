/*
 * ne_vio_test.c — 16-bit VIO and KBD calls from a 16-bit OS/2 program
 * built with Open Watcom's 16-bit C runtime (wcl -bt=os2).
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * The 16-bit VIOCALLS / KBDCALLS run Warpine's VIO / KBD code with their
 * arguments widened (ne_sub16.rs). Checks: VioGetMode, VioSetCurPos /
 * VioGetCurPos, VioWrtCharStrAtt read back with VioReadCellStr,
 * VioWrtNChar, VioScrollUp clearing a row, the logical video buffer
 * (VioGetBuf, VioShowBuf, VioGetPhysBuf refused), the full-screen
 * protocol's refusals, VioCheckCharType, the mouse hot key,
 * VioGetFont / VioSetFont (8 x 16 only, the font a
 * far pointer), KbdGetStatus, and KbdCharIn
 * reading the key the test pipes in ("k"). Output lines are
 * "ne_vio_test: <check>: ok" (or FAIL); the exit code is the failures.
 */
#define INCL_VIO
#define INCL_KBD
#define INCL_MOU
#include <os2.h>
#include <stdio.h>
#include <string.h>

/* In Open Watcom's 16-bit os2.lib but not its 1.x headers. */
USHORT APIENTRY VioCheckCharType( PUSHORT, USHORT, USHORT, HVIO );
USHORT APIENTRY MouGetHotKey( PUSHORT, HMOU );
USHORT APIENTRY MouSetHotKey( PUSHORT, HMOU );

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
    {
        /* The logical video buffer, a far pointer here; everything is read
         * before the check lines print. */
        ULONG       lvb = 0;
        USHORT      cb_lvb = 0;
        USHORT      got, past, phys;
        BYTE __far  *p;
        int         holds, shown, follows;
        VIOPHYSBUF  pb;

        got = VioGetBuf( &lvb, &cb_lvb, 0 );
        p = (BYTE __far *)lvb;
        holds = p[(7 * 80 + 2) * 2] == 'W' && p[(7 * 80 + 2) * 2 + 1] == 0x1E;
        p[10 * 80 * 2] = 'L';
        p[10 * 80 * 2 + 1] = 0x2F;
        len = 2;
        shown = VioShowBuf( 10 * 80 * 2, 2, 0 ) == 0
             && VioReadCellStr( cells, &len, 10, 0, 0 ) == 0
             && cells[0] == 'L' && cells[1] == 0x2F;
        VioWrtNChar( "Z", 1, 11, 0, 0 );
        follows = p[11 * 80 * 2] == 'Z';
        past = VioShowBuf( cb_lvb, 2, 0 );
        phys = VioGetPhysBuf( &pb, 0 );
        check( "VioGetBuf", got, 0 );
        check( "-> 80x25 cells", cb_lvb, 4000 );
        check( "-> the buffer holds the screen", holds, 1 );
        check( "VioShowBuf shows a changed cell", shown, 1 );
        check( "-> the buffer follows VIO output", follows, 1 );
        check( "VioShowBuf past the buffer", past, 421 );
        check( "VioGetPhysBuf (no full-screen session)", phys, 494 );
    }
    {
        USHORT notify = 0;
        check( "VioSavRedrawUndo without an owner", VioSavRedrawUndo( 0, 0, 0 ), 428 );
        check( "VioModeWait refuses a bad request", VioModeWait( 1, &notify, 0 ), 421 );
    }
    {
        static BYTE font[4096];
        VIOFONTINFO fi;
        int         i, lit = 0;
        USHORT      rc;
        fi.cb = sizeof( fi ); fi.type = VGFI_GETROMFONT; fi.cxCell = 8; fi.cyCell = 16;
        fi.pbData = font; fi.cbData = sizeof( font );
        rc = VioGetFont( &fi, 0 );
        for( i = 0; i < 16; i++ ) lit |= font['A' * 16 + i];
        check( "VioGetFont ROM 8x16", rc, 0 );
        check( "-> 'A' has a glyph", lit != 0, 1 );
        fi.type = VGFI_GETCURFONT; fi.cxCell = 8; fi.cyCell = 8;
        check( "VioSetFont 8x8 refused", VioSetFont( &fi, 0 ), 467 );
        fi.cyCell = 16;
        check( "VioSetFont of the ROM font", VioSetFont( &fi, 0 ), 0 );
    }
    {
        USHORT    type = 0xFFFF, hot = 0xFFFF;
        HMOU      hmou;
        check( "VioCheckCharType (a plain cell)", VioCheckCharType( &type, 0, 0, 0 ) == 0 && type == 0, 1 );
        if( MouOpen( NULL, &hmou ) == 0 ) {
            check( "MouGetHotKey", MouGetHotKey( &hot, hmou ), 0 );
            check( "MouSetHotKey", MouSetHotKey( &hot, hmou ), 0 );
            MouClose( hmou );
        }
        /* Headless there is no mouse: MouOpen fails and the checks are skipped. */
    }
    ki.cb = sizeof( ki );
    check( "KbdGetStatus", KbdGetStatus( &ki, 0 ), 0 );
    check( "KbdCharIn (the piped key)", KbdCharIn( &key, IO_WAIT, 0 ), 0 );
    check( "-> 'k'", key.chChar, 'k' );
    printf( "ne_vio_test: done %d/%d\n", checks - failures, checks );
    return failures;
}
