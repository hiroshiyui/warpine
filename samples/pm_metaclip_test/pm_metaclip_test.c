/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_metaclip_test.c - a metafile on the clipboard between programs
 * (ADR-0212 step 4).
 *
 * The program records a metafile (a blue box, described "Clip"), puts it
 * on the clipboard (WinSetClipbrdData(CF_METAFILE)) and starts itself
 * again as a child (the argument in pib_pchcmd, never in argv), waiting
 * for it:
 *
 *   - "paste": the child finds CF_METAFILE on the clipboard, a metafile
 *     of its own that plays the blue box and has the description;
 *   - after the parent emptied the clipboard, "none": the child finds no
 *     metafile there;
 *   - "empty" (round ten K2): the parent puts a metafile and text there
 *     again, the child empties the clipboard, and the parent then finds
 *     neither: its metafile is freed, though it set both itself.
 *
 * Each check prints "pm_metaclip_test: <name>: ok" or ": FAIL ...", the
 * child's as "pm_metaclip_child: ..."; the parent ends with
 * "pm_metaclip_test: done <passed>/<total>", a child's result (its
 * failed checks) counted as one check.
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DEV
#define INCL_DOS
#define INCL_DOSERRORS
#define INCL_GPIMETAFILES
#include <os2.h>
#include <stdio.h>
#include <string.h>

static int         passed, total;
static const char *who = "pm_metaclip_test";

static void check( const char *name, LONG got, LONG want )
{
    total++;
    if( got == want ) { passed++; printf( "%s: %s: ok\n", who, name ); }
    else printf( "%s: %s: FAIL got %ld want %ld\n", who, name, got, want );
    fflush( stdout );
}

/* The command line's arguments: the second string at pib_pchcmd. */
static const char *arguments( void )
{
    PTIB ptib;
    PPIB ppib;
    DosGetInfoBlocks( &ptib, &ppib );
    if( ppib->pib_pchcmd == NULL ) return "";
    return ppib->pib_pchcmd + strlen( ppib->pib_pchcmd ) + 1;
}

/* Run this program again with `mode`, and wait: its result code, or -1. */
static LONG run_child( const char *mode )
{
    PTIB        ptib;
    PPIB        ppib;
    char        me[CCHMAXPATH], args[CCHMAXPATH + 16];
    RESULTCODES res;

    DosGetInfoBlocks( &ptib, &ppib );
    if( DosQueryModuleName( ppib->pib_hmte, sizeof( me ), me ) != NO_ERROR ) return -1;
    memset( args, 0, sizeof( args ) );
    strcpy( args, me );
    strcpy( args + strlen( me ) + 1, mode );
    if( DosExecPgm( NULL, 0, EXEC_SYNC, (PSZ)args, NULL, &res, (PSZ)me ) != NO_ERROR ) return -1;
    return (LONG)res.codeResult;
}

/* The colour metafile `hmf` plays at (20,20) of a green memory bitmap,
 * and its description. */
static LONG played( HAB hab, HMF hmf, char *desc, LONG len )
{
    SIZEL             sizl = { 0, 0 };
    BITMAPINFOHEADER2 bmih;
    HDC               hdc = DevOpenDC( hab, OD_MEMORY, "*", 0L, NULL, NULLHANDLE );
    HPS               hps = GpiCreatePS( hab, hdc, &sizl, PU_PELS | GPIT_MICRO | GPIA_ASSOC );
    HBITMAP           hbm;
    POINTL            p;
    LONG              got;

    memset( &bmih, 0, sizeof bmih );
    bmih.cbFix = 16; bmih.cx = 100; bmih.cy = 60; bmih.cPlanes = 1; bmih.cBitCount = 24;
    hbm = GpiCreateBitmap( hps, &bmih, 0, NULL, NULL );
    GpiSetBitmap( hps, hbm );
    GpiSetColor( hps, CLR_GREEN );
    p.x = 0; p.y = 0; GpiMove( hps, &p );
    p.x = 99; p.y = 59; GpiBox( hps, DRO_FILL, &p, 0, 0 );
    GpiPlayMetaFile( hps, hmf, 0, NULL, NULL, len, desc );
    p.x = 20; p.y = 20;
    got = GpiQueryPel( hps, &p );
    GpiSetBitmap( hps, NULLHANDLE );
    GpiDeleteBitmap( hbm );
    GpiDestroyPS( hps );
    DevCloseDC( hdc );
    return( got );
}

static int child( HAB hab, const char *mode )
{
    HMF   hmf;
    ULONG info = 0;
    char  desc[ 16 ];

    who = "pm_metaclip_child";
    check( "WinOpenClipbrd", WinOpenClipbrd( hab ), TRUE );
    if( strcmp( mode, "empty" ) == 0 ) {
        check( "WinEmptyClipbrd", WinEmptyClipbrd( hab ), TRUE );
        WinCloseClipbrd( hab );
        return( total - passed );
    }
    hmf = WinQueryClipbrdData( hab, CF_METAFILE );
    if( strcmp( mode, "paste" ) == 0 ) {
        check( "a metafile on the clipboard", hmf != NULLHANDLE, TRUE );
        check( "its format information", WinQueryClipbrdFmtInfo( hab, CF_METAFILE, &info ) && info == CFI_HANDLE, TRUE );
        desc[ 0 ] = 0;
        check( "it plays the other program's picture", played( hab, hmf, desc, sizeof desc ), CLR_BLUE );
        check( "with its description", strcmp( desc, "Clip" ), 0 );
        check( "the same handle while the clipboard stays",
               WinCloseClipbrd( hab ) && WinOpenClipbrd( hab ) && WinQueryClipbrdData( hab, CF_METAFILE ) == hmf, TRUE );
    } else {
        check( "no metafile on an emptied clipboard", hmf, NULLHANDLE );
        check( "nor its format", WinQueryClipbrdFmtInfo( hab, CF_METAFILE, &info ), FALSE );
    }
    WinCloseClipbrd( hab );
    return( total - passed );
}

/* A metafile of a blue box, described "Clip". */
static HMF record_box( HAB hab )
{
    DEVOPENSTRUC dop;
    SIZEL        sizl = { 0, 0 };
    HDC          hdc;
    HPS          hps;
    POINTL       p;

    memset( &dop, 0, sizeof dop );
    dop.pszDriverName = "DISPLAY";
    dop.pszComment = "Clip";
    hdc = DevOpenDC( hab, OD_METAFILE, "*", 5, (PDEVOPENDATA)&dop, NULLHANDLE );
    hps = GpiCreatePS( hab, hdc, &sizl, PU_PELS | GPIA_ASSOC );
    GpiSetColor( hps, CLR_BLUE );
    p.x = 10; p.y = 10; GpiMove( hps, &p );
    p.x = 60; p.y = 40; GpiBox( hps, DRO_FILL, &p, 0, 0 );
    GpiAssociate( hps, NULLHANDLE );
    GpiDestroyPS( hps );
    return( DevCloseDC( hdc ) );
}

int main( void )
{
    HAB          hab = WinInitialize( 0 );
    HMQ          hmq = WinCreateMsgQueue( hab, 0 );
    const char  *mode = arguments();
    HMF          hmf;
    PVOID        text;
    char         desc[ 16 ];
    int          failed;

    if( mode[ 0 ] != 0 ) {
        failed = child( hab, mode );
        WinDestroyMsgQueue( hmq );
        WinTerminate( hab );
        return( failed );
    }

    hmf = record_box( hab );

    check( "WinOpenClipbrd", WinOpenClipbrd( hab ), TRUE );
    WinEmptyClipbrd( hab );
    check( "a handle that is no metafile is refused", WinSetClipbrdData( hab, 0x1234, CF_METAFILE, CFI_HANDLE ), FALSE );
    check( "WinSetClipbrdData(CF_METAFILE)", WinSetClipbrdData( hab, hmf, CF_METAFILE, CFI_HANDLE ), TRUE );
    check( "the program's own handle", WinQueryClipbrdData( hab, CF_METAFILE ), (LONG)hmf );
    check( "which is the clipboard's now, not to delete", GpiDeleteMetaFile( hmf ), FALSE );
    WinCloseClipbrd( hab );
    check( "the child pasted it", run_child( "paste" ), 0 );

    /* Still this program's handle: nobody changed the clipboard. */
    check( "WinOpenClipbrd again", WinOpenClipbrd( hab ), TRUE );
    check( "the handle is kept", WinQueryClipbrdData( hab, CF_METAFILE ), (LONG)hmf );
    desc[ 0 ] = 0;
    check( "and still plays", played( hab, hmf, desc, sizeof desc ), CLR_BLUE );
    check( "WinEmptyClipbrd", WinEmptyClipbrd( hab ), TRUE );
    check( "frees the clipboard's metafile", GpiDeleteMetaFile( hmf ), FALSE );
    WinCloseClipbrd( hab );
    check( "the child found none", run_child( "none" ), 0 );

    /* Another program empties the clipboard: what this program set there
     * goes, its metafile freed and its text gone, though nothing it holds
     * tells it so but the session's clipboard. */
    hmf = record_box( hab );
    text = NULL;
    DosAllocSharedMem( &text, NULL, 10, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_GIVEABLE );
    if( text != NULL ) strcpy( (char *)text, "Clip text" );
    check( "WinOpenClipbrd, to set both", WinOpenClipbrd( hab ), TRUE );
    WinEmptyClipbrd( hab );
    check( "a metafile and", WinSetClipbrdData( hab, hmf, CF_METAFILE, CFI_HANDLE ), TRUE );
    check( "text on the clipboard", WinSetClipbrdData( hab, (ULONG)text, CF_TEXT, CFI_POINTER ), TRUE );
    WinCloseClipbrd( hab );
    check( "the child emptied the clipboard", run_child( "empty" ), 0 );
    check( "WinOpenClipbrd after it", WinOpenClipbrd( hab ), TRUE );
    check( "the metafile is gone", WinQueryClipbrdData( hab, CF_METAFILE ), 0 );
    check( "and freed", GpiDeleteMetaFile( hmf ), FALSE );
    check( "the text is gone too", WinQueryClipbrdData( hab, CF_TEXT ), 0 );
    WinCloseClipbrd( hab );

    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    printf( "pm_metaclip_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
