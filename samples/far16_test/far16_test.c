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
 * DOS16GETVERSION, DOS16GETPID's thread and process, VIO16GETCURPOS after a
 * 32-bit VioSetCurPos. "far16_test: <check>: ok" (or FAIL) per check; the
 * exit code is the failures.
 */
#define INCL_DOS
#define INCL_VIO
#include <os2.h>
#include <stdio.h>

APIRET16 APIENTRY16 DOS16GETINFOSEG( PSEL psel_global, PSEL psel_local );
APIRET16 APIENTRY16 DOS16GETVERSION( PUSHORT pversion );
APIRET16 APIENTRY16 DOS16GETPID( PUSHORT ppidinfo );
APIRET16 APIENTRY16 VIO16GETCURPOS( PUSHORT prow, PUSHORT pcol, USHORT hvio );
/* DOSCALLS 426, EAX in and out (as the thunks call it). */
ULONG DosSelToFlat( ULONG sel_off );
#pragma aux DosSelToFlat "DosSelToFlat" parm [eax] value [eax] modify [ecx edx]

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

int main( void )
{
    PTIB    ptib;
    PPIB    ppib;
    SEL     gsel = 0, lsel = 0;
    USHORT  version = 0, row = 0, col = 0;
    USHORT  pidinfo[3] = { 0, 0, 0 };
    USHORT *linfo;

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
    printf( "far16_test: done %d/%d\n", checks - failures, checks );
    return failures;
}
