/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_cnrlazy_test.c - the lazy drag between containers under Warpine
 * (PM Reference: CN_PICKUP, CN_DROPNOTIFY, CNRLAZYDRAGINFO, CRA_PICKED;
 * ADR-0045 addendum)
 *
 * A frame at desktop (100, 200), 400 x 300; its client's (0, 0) is screen
 * (102, 567), screen y = 567 - client y. Two containers in text view, both
 * owned by the client: "Source" at client (10, 60), 180 x 200, with the
 * records "alpha" and "beta"; "Target" at client (210, 60), 180 x 200,
 * with the record "bin". The first record of each is its top row.
 *
 * The client, as the containers' owner:
 *   CN_PICKUP from the source: over a record it marks the record
 *   CRA_PICKED, adds it to the drag set and calls DrgLazyDrag (the client
 *   the source window); over white space it only counts;
 *   CN_DRAGOVER from the target: DOR_DROP, DO_MOVE;
 *   CN_DROPNOTIFY from the target: the CNRLAZYDRAGINFO is checked;
 *   CN_DROP: counted (a lazy drop gives CN_DROPNOTIFY instead);
 *   DM_DROPNOTIFY (the source's): frees the DRAGINFO and takes CRA_PICKED
 *   away.
 *
 * The integration test picks up "alpha" with Alt and button 2, then
 * white space in the source; moves the pointer over "bin"; drops there
 * with Shift and button 2; closes the window with Alt+F4.
 *
 * Each check is written to stdout:
 *
 *   pm_cnrlazy_test: <name>: ok
 *   pm_cnrlazy_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_cnrlazy_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_WINSTDCNR
#define INCL_WINSTDDRAG
#include <os2.h>
#include <string.h>

#define ID_SOURCE 1
#define ID_TARGET 2

static HAB  hab;
static HWND frame, client, source, target;
static PRECORDCORE alpha, beta, bin;
static int  n_checks = 0;
static int  n_passed = 0;

static PDRAGINFO pd = NULL;
static int  n_pickup = 0, pickup_from_source = 0, pickup_on_alpha = 0, pickup_on_space = 0;
static int  lazy_ok = 0, picked_shown = 0;
static int  n_over = 0, n_drop = 0;
static int  n_dropnotify = 0, lazy_info = 0, lazy_record = 0, lazy_target = 0;
static int  n_notify = 0, notify_target = 0, unpicked = 0;

static char *append_str( char *p, const char *s )
{
    while( *s ) *p++ = *s++;
    *p = '\0';
    return p;
}

static char *append_long( char *p, LONG n )
{
    char  tmp[12];
    int   i = 0;
    ULONG u = n < 0 ? (ULONG)-n : (ULONG)n;
    if( n < 0 ) *p++ = '-';
    do { tmp[i++] = (char)( '0' + u % 10 ); u /= 10; } while( u );
    while( i ) *p++ = tmp[--i];
    *p = '\0';
    return p;
}

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void check( const char *what, LONG got, LONG want )
{
    char  line[160];
    char *p = append_str( append_str( line, "pm_cnrlazy_test: " ), what );
    if( got == want ) {
        append_str( p, ": ok\r\n" );
        n_passed++;
    } else {
        p = append_long( append_str( p, ": FAIL got " ), got );
        append_str( append_long( append_str( p, " want " ), want ), "\r\n" );
    }
    write_stdout( line );
    n_checks++;
}

/* A container in text view at client (x, 60), 180 x 200, with `n` records
 * named `names`; the records in `recs`. */
static HWND make_container( LONG x, USHORT id, int n, PSZ *names, PRECORDCORE *recs )
{
    HWND          cnr = WinCreateWindow( client, WC_CONTAINER, "", WS_VISIBLE | CCS_SINGLESEL,
                                         x, 60, 180, 200, client, HWND_TOP, id, NULL, NULL );
    CNRINFO       ci;
    RECORDINSERT  ri;
    PRECORDCORE   first, r;
    int           i;

    memset( &ci, 0, sizeof( ci ) );
    ci.cb = sizeof( ci );
    ci.flWindowAttr = CV_TEXT;
    WinSendMsg( cnr, CM_SETCNRINFO, MPFROMP( &ci ), MPFROMLONG( CMA_FLWINDOWATTR ) );
    first = (PRECORDCORE)WinSendMsg( cnr, CM_ALLOCRECORD, MPFROMLONG( 0 ), MPFROMLONG( n ) );
    for( r = first, i = 0; r != NULL && i < n; r = r->preccNextRecord, i++ ) {
        r->pszText = names[i];
        r->pszIcon = names[i];
        r->pszName = names[i];
        recs[i] = r;
    }
    memset( &ri, 0, sizeof( ri ) );
    ri.cb = sizeof( ri );
    ri.pRecordOrder = (PRECORDCORE)CMA_END;
    ri.pRecordParent = NULL;
    ri.zOrder = CMA_TOP;
    ri.fInvalidateRecord = TRUE;
    ri.cRecordsInsert = n;
    WinSendMsg( cnr, CM_INSERTRECORD, MPFROMP( first ), MPFROMP( &ri ) );
    return cnr;
}

/* CN_PICKUP: the record under the pointer joins the drag set. */
static void pickup( PCNRDRAGINIT p )
{
    DRAGITEM di;

    n_pickup++;
    if( p->hwndCnr == source ) pickup_from_source++;
    if( p->pRecord == NULL ) {
        pickup_on_space++;
        return;
    }
    if( p->pRecord == alpha ) pickup_on_alpha++;
    WinSendMsg( source, CM_SETRECORDEMPHASIS, MPFROMP( p->pRecord ), MPFROM2SHORT( TRUE, CRA_PICKED ) );
    picked_shown = WinSendMsg( source, CM_QUERYRECORDEMPHASIS, MPFROMLONG( CMA_FIRST ),
                               MPFROMSHORT( CRA_PICKED ) ) == (MRESULT)p->pRecord;
    pd = DrgAllocDraginfo( 1 );
    if( pd == NULL ) return;
    memset( &di, 0, sizeof( di ) );
    di.hwndItem = source;
    di.ulItemID = (ULONG)p->pRecord;
    di.hstrType = DrgAddStrHandle( "Plain Text" );
    di.hstrRMF = DrgAddStrHandle( "<DRM_SHAREDMEM,DRF_TEXT>" );
    di.hstrContainerName = DrgAddStrHandle( "C:\\" );
    di.hstrSourceName = DrgAddStrHandle( "alpha" );
    di.hstrTargetName = DrgAddStrHandle( "alpha" );
    di.fsSupportedOps = DO_COPYABLE | DO_MOVEABLE;
    DrgSetDragitem( pd, &di, sizeof( di ), 0 );
    if( DrgLazyDrag( client, pd, NULL, 0, NULL ) ) lazy_ok++;
}

static void final_checks( void )
{
    check( "CN_PICKUP for each Alt+button 2 over the source", n_pickup, 2 );
    check( "... its CNRDRAGINIT names the source container", pickup_from_source, 2 );
    check( "... the record under the pointer", pickup_on_alpha, 1 );
    check( "... NULL over white space", pickup_on_space, 1 );
    check( "CRA_PICKED set on the picked record", picked_shown, TRUE );
    check( "DrgLazyDrag from the pick-up", lazy_ok, 1 );
    check( "the target container's owner got CN_DRAGOVER", n_over > 0, TRUE );
    check( "a lazy drop: CN_DROPNOTIFY", n_dropnotify, 1 );
    check( "... not CN_DROP", n_drop, 0 );
    check( "... its CNRLAZYDRAGINFO: the drag's DRAGINFO", lazy_info, TRUE );
    check( "... the record dropped on", lazy_record, TRUE );
    check( "... the target container", lazy_target, TRUE );
    check( "DM_DROPNOTIFY to the source", n_notify, 1 );
    check( "... naming the target container", notify_target, TRUE );
    check( "CRA_PICKED taken away after the drop", unpicked, TRUE );
}

static MRESULT EXPENTRY ClientProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinQueryWindowRect( hwnd, &r );
        WinFillRect( hps, &r, CLR_PALEGRAY );
        WinEndPaint( hps );
        return 0;
    }
    case WM_CONTROL:
        switch( SHORT2FROMMP( mp1 ) ) {
        case CN_PICKUP:
            if( SHORT1FROMMP( mp1 ) == ID_SOURCE ) pickup( (PCNRDRAGINIT)mp2 );
            return 0;
        case CN_DRAGOVER:
            if( SHORT1FROMMP( mp1 ) == ID_TARGET ) {
                n_over++;
                return MRFROM2SHORT( DOR_DROP, DO_MOVE );
            }
            return MRFROM2SHORT( DOR_NEVERDROP, 0 );
        case CN_DROP:
            n_drop++;
            return 0;
        case CN_DROPNOTIFY: {
            PCNRLAZYDRAGINFO p = (PCNRLAZYDRAGINFO)mp2;
            n_dropnotify++;
            lazy_info = p->pDragInfo == pd;
            lazy_record = p->pRecord == bin;
            lazy_target = p->hwndTarget == target;
            return 0;
        }
        }
        break;
    case DM_DROPNOTIFY:
        n_notify++;
        notify_target = (HWND)mp2 == target;
        WinSendMsg( source, CM_SETRECORDEMPHASIS, MPFROMP( alpha ), MPFROM2SHORT( FALSE, CRA_PICKED ) );
        unpicked = WinSendMsg( source, CM_QUERYRECORDEMPHASIS, MPFROMLONG( CMA_FIRST ),
                               MPFROMSHORT( CRA_PICKED ) ) == NULL;
        DrgFreeDraginfo( (PDRAGINFO)mp1 );
        return 0;
    case WM_CLOSE:
        final_checks();
        WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

int main( void )
{
    HMQ         hmq;
    QMSG        qmsg;
    ULONG       flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER;
    char        line[48];
    PSZ         source_names[2] = { "alpha", "beta" };
    PSZ         target_names[1] = { "bin" };
    PRECORDCORE recs[2];

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "CnrLazyTest", ClientProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "CnrLazyTest",
                                "Container lazy drag", WS_VISIBLE, NULLHANDLE, 0, &client );
    WinSetWindowPos( frame, HWND_TOP, 100, 200, 400, 300, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    source = make_container( 10, ID_SOURCE, 2, source_names, recs );
    alpha = recs[0];
    beta = recs[1];
    target = make_container( 210, ID_TARGET, 1, target_names, recs );
    bin = recs[0];

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    WinDestroyWindow( frame );
    append_str( append_long( append_str( append_long( append_str( line, "pm_cnrlazy_test: done " ),
                n_passed ), "/" ), n_checks ), "\r\n" );
    write_stdout( line );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
