/*
 * ne_shr_test.c — 16-bit shared segments between a 32-bit parent and a
 * 16-bit child (ADR-0134, ADR-0049).
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * The parent makes \SHAREMEM\NESHR with OBJ_TILE (so a 16-bit selector
 * reaches it: it starts a tile), writes "from32", and runs ne_shr_child
 * (beside it) synchronously; then it checks the child's "from16" at
 * offset 16, and reads the segment the child gave it through the selector
 * the child left at offset 32. "ne_shr_test: <check>: ok" (or FAIL); the
 * child's lines come between.
 */
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

ULONG DosSelToFlat( ULONG sel_off );
#pragma aux DosSelToFlat "DosSelToFlat" parm [eax] value [eax] modify [ecx edx]

static int checks, failures;

static void check( const char *what, long got, long want )
{
    checks++;
    if( got == want ) {
        printf( "ne_shr_test: %s: ok\n", what );
    } else {
        failures++;
        printf( "ne_shr_test: %s: FAIL got %ld want %ld\n", what, got, want );
    }
}

int main( void )
{
    PVOID       blk;
    char       *p;
    PTIB        ptib;
    PPIB        ppib;
    char        child[260], args[300], fail[64];
    char       *slash;
    RESULTCODES res;
    USHORT      sel;

    check( "DosAllocSharedMem(OBJ_TILE)",
           DosAllocSharedMem( &blk, "\\SHAREMEM\\NESHR", 4096, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_TILE ), 0 );
    p = blk;
    check( "-> it starts a tile", ( (ULONG)blk & 0xFFFF ) == 0, 1 );
    strcpy( p, "from32" );

    DosGetInfoBlocks( &ptib, &ppib );
    DosQueryModuleName( ppib->pib_hmte, sizeof( child ), child );
    slash = strrchr( child, '\\' );
    strcpy( slash != NULL ? slash + 1 : child, "NE_SHR_C.EXE" );
    strcpy( args, child );
    args[strlen( args ) + 1] = '\0';
    check( "DosExecPgm(the 16-bit child)",
           DosExecPgm( fail, sizeof( fail ), EXEC_SYNC, (PSZ)args, NULL, &res, (PSZ)child ), 0 );
    check( "-> its checks passed", res.codeResult, 0 );
    check( "the child's text", strcmp( p + 16, "from16" ), 0 );
    sel = *(USHORT *)( p + 32 );
    check( "the given segment's selector", sel != 0, 1 );
    if( sel != 0 ) {
        check( "-> the given segment's text", strcmp( (char *)DosSelToFlat( (ULONG)sel << 16 ), "given16" ), 0 );
    }
    DosFreeMem( blk );
    printf( "ne_shr_test: done %d/%d\n", checks - failures, checks );
    return failures;
}
