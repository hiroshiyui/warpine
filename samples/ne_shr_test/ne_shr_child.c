/*
 * ne_shr_child.c — the 16-bit side of ne_shr_test (Open Watcom's 16-bit
 * C runtime): 16-bit shared segments (ADR-0134, ADR-0049).
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * Started by ne_shr_test (32-bit), which made \SHAREMEM\NESHR with
 * OBJ_TILE and wrote "from32" into it. Checks: DosGetShrSeg finds it and
 * reads the parent's text, writes "from16" at offset 16; a named segment
 * of its own (DosAllocShrSeg, again ERROR_ALREADY_EXISTS, a bad name
 * ERROR_INVALID_NAME, DosGetShrSeg gives the same selector, DosFreeSeg per
 * use); a giveable segment given to the parent (DosGiveSeg), its selector
 * left at offset 32; DosGetSeg of a gettable segment, and of one that is
 * not. "ne_shr_child: <check>: ok" (or FAIL); the exit code is the failures.
 */
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

static int checks, failures;

static void check( const char *what, long got, long want )
{
    checks++;
    if( got == want ) {
        printf( "ne_shr_child: %s: ok\n", what );
    } else {
        failures++;
        printf( "ne_shr_child: %s: FAIL got %ld want %ld\n", what, got, want );
    }
}

int main( void )
{
    SEL         shr = 0, own = 0, again = 0, given = 0, recip = 0, gettable = 0, plain = 0;
    char __far *p;
    PIDINFO     pi;

    check( "DosGetShrSeg(the parent's block)", DosGetShrSeg( "\\SHAREMEM\\NESHR", &shr ), 0 );
    p = MAKEP( shr, 0 );
    check( "-> the parent's text", _fstrcmp( p, "from32" ), 0 );
    _fstrcpy( p + 16, "from16" );

    check( "DosAllocShrSeg(a named segment)", DosAllocShrSeg( 200, "\\SHAREMEM\\NE16", &own ), 0 );
    check( "-> an LDT selector at RPL 3", ( own & 7 ) == 7, 1 );
    check( "the same name again", DosAllocShrSeg( 200, "\\SHAREMEM\\NE16", &again ), 183 );
    check( "a name outside \\SHAREMEM\\", DosAllocShrSeg( 200, "\\PIPE\\X", &again ), 123 );
    check( "DosGetShrSeg(its own name)", DosGetShrSeg( "\\SHAREMEM\\NE16", &again ), 0 );
    check( "-> the same selector", again, own );
    check( "DosGetShrSeg(no such name)", DosGetShrSeg( "\\SHAREMEM\\NONE", &again ), 2 );
    check( "DosFreeSeg(the second use)", DosFreeSeg( own ), 0 );
    check( "DosFreeSeg(the first)", DosFreeSeg( own ), 0 );
    check( "-> the name is free", DosGetShrSeg( "\\SHAREMEM\\NE16", &again ), 2 );

    DosGetPID( &pi );
    check( "DosAllocSeg(giveable)", DosAllocSeg( 100, &given, 1 ), 0 );
    _fstrcpy( MAKEP( given, 0 ), "given16" );
    check( "DosGiveSeg(to the parent)", DosGiveSeg( given, pi.pidParent, &recip ), 0 );
    *(SEL __far *)( p + 32 ) = recip;
    check( "DosAllocSeg(not shared)", DosAllocSeg( 100, &plain, 0 ), 0 );
    check( "DosGiveSeg(not giveable)", DosGiveSeg( plain, pi.pidParent, &recip ), 5 );
    check( "DosAllocSeg(gettable)", DosAllocSeg( 100, &gettable, 2 ), 0 );
    check( "DosGetSeg(gettable)", DosGetSeg( gettable ), 0 );
    check( "DosGetSeg(not gettable)", DosGetSeg( plain ), 5 );
    printf( "ne_shr_child: done %d/%d\n", checks - failures, checks );
    return failures;
}
