/*
 * far16_test.c — a 32-bit program calling 16-bit APIs through Open
 * Watcom's Far16 thunks (APIENTRY16 = _Far16 _Pascal; ADR-0134 addendum).
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * The compiler converts the pointer arguments to 16:16 and calls
 * __Far16Pascal2, which switches to a 16:16 view of the stack and jumps
 * to 16-bit code in the program; that code far-calls the 16-bit entry
 * point (in Warpine's 16-bit thunk tile) and jumps back to 32-bit code.
 * Checks: DOS16GETINFOSEG's selectors and the LINFOSEG's process id,
 * DOS16GETVERSION, DOS16GETPID's thread and process, DOS16SETSIGHANDLER and
 * DOS16FLAGPROCESS as LIBCn's start-up and kill() use them; then VIO, KBD
 * and MOU, 16-bit subsystems whose calls the headers declare APIENTRY16:
 * the mode, the cursor, cells written and read back, a scroll, the logical
 * video buffer (its 16:16 address), the refusals of the full-screen protocol
 * and of a replacement (VioRegister and the others, ADR-0220),
 * the font (a 16:16 pointer in a structure), KbdGetStatus, KbdPeek and
 * KbdCharIn reading the key the test pipes in ("k"), and the mouse where
 * there is one. Last, shared memory with OBJ_TILE: this program again
 * ("child") finds it at a tile's start and writes to it. With "removed" it
 * makes a call only 16-bit programs made, which ends it. "far16_test: <check>: ok" (or FAIL) per check; the
 * exit code is the failures.
 */
#define INCL_DOS
#define INCL_DOSERRORS
#define INCL_VIO
#define INCL_KBD
#define INCL_MOU
#include <os2.h>
#include <stdio.h>
#include <string.h>

APIRET16 APIENTRY16 DOS16GETINFOSEG( PSEL psel_global, PSEL psel_local );
APIRET16 APIENTRY16 DOS16GETVERSION( PUSHORT pversion );
APIRET16 APIENTRY16 DOS16GETPID( PUSHORT ppidinfo );
APIRET16 APIENTRY16 DOS16SETSIGHANDLER( ULONG pfn, PULONG pprev, PUSHORT paction, USHORT action, USHORT sig );
APIRET16 APIENTRY16 DOS16FLAGPROCESS( USHORT pid, USHORT action, USHORT flag, USHORT arg );
/* A call only 16-bit programs made: Warpine no longer provides it. */
APIRET16 APIENTRY16 DOS16GETMACHINEMODE( PCHAR pmode );
APIRET16 APIENTRY16 VIO16GETCURPOS( PUSHORT prow, PUSHORT pcol, USHORT hvio );
/* DOSCALLS 426, EAX in and out (as the thunks call it). */
ULONG DosSelToFlat( ULONG sel_off );
#pragma aux DosSelToFlat "DosSelToFlat" parm [eax] value [eax] modify [ecx edx]

/* OS/2 1.x's SIGA_ACCEPT and SIG_PFLG_A (Open Watcom's 16-bit bsedos.h). */
#define SIGA16_ACCEPT 2
#define SIG16_PFLG_A  5

static int checks, failures;

static void check( const char *what, long got, long want )
{
    checks++;
    if( got == want ) {
        printf( "far16_test: %s: ok\n", what );
    } else {
        failures++;
        printf( "far16_test: %s: FAIL got %ld want %ld\n", what, got, want );
    }
}

/* VIO, KBD and MOU through their 16-bit entry points. */
static void subsystems( void )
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
        BYTE        *p;
        int         holds, shown, follows;
        VIOPHYSBUF  pb;

        got = VioGetBuf( &lvb, &cb_lvb, 0 );
        p = (BYTE *)DosSelToFlat( lvb );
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
        USHORT    buttons = 0, mask = 0;
        PTRLOC    where;
        HMOU      hmou;
        if( MouOpen( NULL, &hmou ) == 0 ) {
            check( "MouGetNumButtons", MouGetNumButtons( &buttons, hmou ), 0 );
            check( "MouGetEventMask", MouGetEventMask( &mask, hmou ), 0 );
            check( "MouGetPtrPos", MouGetPtrPos( &where, hmou ), 0 );
            MouClose( hmou );
        }
        /* Headless there is no mouse: MouOpen fails, but answers. */
    }
    /* Replacing the subsystems' calls is refused (ADR-0220). */
    check( "VioRegister", VioRegister( "SUBSYS", "ROUTER", 1, 0 ), ERROR_VIO_REGISTER );
    check( "KbdRegister", KbdRegister( "SUBSYS", "ROUTER", 1 ), ERROR_KBD_REGISTER );
    check( "MouRegister", MouRegister( "SUBSYS", "ROUTER", 1 ), ERROR_MOUSE_REGISTER );
    ki.cb = sizeof( ki );
    check( "KbdGetStatus", KbdGetStatus( &ki, 0 ), 0 );
    check( "KbdPeek", KbdPeek( &key, 0 ), 0 );
    check( "KbdCharIn (the piped key)", KbdCharIn( &key, IO_WAIT, 0 ), 0 );
    check( "-> 'k'", key.chChar, 'k' );
}

#define SHARED "\\SHAREMEM\\FAR16TILE"

/* Run again as "child": the parent's tiled block, by name. */
static int child( void )
{
    PVOID blk;

    if( DosGetNamedSharedMem( &blk, SHARED, PAG_READ | PAG_WRITE ) != 0 ) return( 1 );
    if( ( (ULONG)blk & 0xFFFF ) != 0 ) return( 2 );
    if( strcmp( blk, "parent" ) != 0 ) return( 3 );
    /* A 16-bit call writes through the block's selector. */
    if( DOS16GETVERSION( (PUSHORT)( (char *)blk + 32 ) ) != 0 ) return( 4 );
    strcpy( (char *)blk + 16, "child" );
    return( 0 );
}

static void tiled_shared_memory( PPIB ppib )
{
    PVOID       blk;
    char       *p;
    char        self[260], args[300], fail[64];
    RESULTCODES res;

    check( "DosAllocSharedMem(OBJ_TILE)",
           DosAllocSharedMem( &blk, SHARED, 4096, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_TILE ), 0 );
    p = blk;
    check( "-> it starts a tile", ( (ULONG)blk & 0xFFFF ) == 0, 1 );
    strcpy( p, "parent" );
    DosQueryModuleName( ppib->pib_hmte, sizeof( self ), self );
    memset( args, 0, sizeof( args ) );
    strcpy( args, self );
    strcpy( args + strlen( args ) + 1, "child" );
    check( "DosExecPgm(this program again)",
           DosExecPgm( fail, sizeof( fail ), EXEC_SYNC, (PSZ)args, NULL, &res, (PSZ)self ), 0 );
    check( "-> the child found the block at a tile", res.codeResult, 0 );
    check( "-> and wrote to it", strcmp( p + 16, "child" ), 0 );
    check( "-> through a 16-bit call too", *(USHORT *)( p + 32 ) >> 8, 20 );
    DosFreeMem( blk );
}

static VOID APIENTRY at_exit( ULONG code )
{
    printf( "far16_test: exit routine ran, code %lu\n", code );
    fflush( stdout );
    DosExitList( EXLST_EXIT, 0 );
}

/* "removed": a 16-bit call Warpine does not provide ends the program, which
 * never sees an answer, after its exit list. */
static int removed( void )
{
    CHAR mode = 0x55;

    DosExitList( EXLST_ADD, at_exit );
    DOS16GETMACHINEMODE( &mode );
    printf( "far16_test: DOS16GETMACHINEMODE returned: FAIL\n" );
    return( 0 );
}

int main( int argc, char **argv )
{
    PTIB    ptib;
    PPIB    ppib;
    SEL     gsel = 0, lsel = 0;
    USHORT  version = 0, row = 0, col = 0;
    USHORT  pidinfo[3] = { 0, 0, 0 };
    USHORT *linfo;

    if( argc > 1 && strcmp( argv[1], "child" ) == 0 ) return( child() );
    if( argc > 1 && strcmp( argv[1], "removed" ) == 0 ) return( removed() );
    DosGetInfoBlocks( &ptib, &ppib );
    check( "DOS16GETINFOSEG", DOS16GETINFOSEG( &gsel, &lsel ), 0 );
    check( "-> LDT selectors at RPL 3", ( gsel & 7 ) == 7 && ( lsel & 7 ) == 7, 1 );
    linfo = (USHORT *)DosSelToFlat( (ULONG)lsel << 16 );
    check( "-> the LINFOSEG's process id", linfo[0], (long)ppib->pib_ulpid );
    check( "DOS16GETVERSION", DOS16GETVERSION( &version ), 0 );
    check( "-> major version 20", version >> 8, 20 );
    check( "DOS16GETPID", DOS16GETPID( pidinfo ), 0 );
    check( "-> the process id", pidinfo[0], (long)ppib->pib_ulpid );
    check( "-> thread 1", pidinfo[1], 1 );
    {
        /* The position is read back before printf moves the cursor. */
        USHORT set = VioSetCurPos( 4, 9, 0 );
        USHORT got = VIO16GETCURPOS( &row, &col, 0 );
        check( "VioSetCurPos", set, 0 );
        check( "VIO16GETCURPOS", got, 0 );
    }
    check( "-> row 4", row, 4 );
    check( "-> column 9", col, 9 );
    {
        ULONG  prev = 1;
        USHORT was = 0xFFFF;
        check( "DOS16SETSIGHANDLER", DOS16SETSIGHANDLER( 0x00070010, &prev, &was, SIGA16_ACCEPT, SIG16_PFLG_A ), 0 );
        check( "-> no handler before", prev, 0 );
        check( "DOS16SETSIGHANDLER back to the default", DOS16SETSIGHANDLER( 0, &prev, &was, 0, SIG16_PFLG_A ), 0 );
        check( "-> the handler it had", prev, 0x00070010 );
        check( "-> and its action", was, SIGA16_ACCEPT );
        check( "DOS16SETSIGHANDLER of no signal", DOS16SETSIGHANDLER( 0, &prev, &was, 0, 0 ), ERROR_INVALID_SIGNAL_NUMBER );
        check( "DOS16FLAGPROCESS of no process", DOS16FLAGPROCESS( 0x7FF1, 1, 0, 0 ) != 0, 1 );
    }
    subsystems();
    tiled_shared_memory( ppib );
    printf( "far16_test: done %d/%d\n", checks - failures, checks );
    return failures;
}
