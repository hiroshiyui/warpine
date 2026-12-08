/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_lazydrag_test.c - the lazy drag (pick up and drop) under Warpine
 * (ADR-0045 addendum)
 *
 * A frame at desktop (100, 200), 400 x 300; its client's (0, 0) is screen
 * (102, 567), screen y = 567 - client y. The client is the source: each
 * WM_PICKUP (button 2 with Alt) adds an item to the drag set (the first
 * makes a DRAGINFO, later ones DrgReallocDraginfo) and calls DrgLazyDrag.
 * A "Target" window of its own class lies at client (250, 50), 120 x 150
 * (screen x 352-472, y 367-517); it accepts the drop. Two push buttons
 * in the client: "Cancel" at (20, 20), 80 x 30 (screen 162, 532) calls
 * DrgCancelLazyDrag, "Drop" at (110, 20), 80 x 30 (screen 252, 532)
 * calls DrgLazyDrop on the target.
 *
 * The integration test:
 *   picks up at the client's (50, 150) and (60, 140) (screen 152, 417 and
 *   162, 427) with Alt and button 2: two WM_PICKUPs, a drag set of two;
 *   moves the pointer over the target: it gets DM_DRAGOVER with the
 *   two-item DRAGINFO (and WM_MOUSEMOVE: the pointer stays free), answers
 *   DOR_DROP;
 *   drops there with Ctrl and button 2: DM_DROP with DO_COPY, then
 *   DM_DROPNOTIFY to the client naming the target, which frees the
 *   DRAGINFO;
 *   picks up again and clicks "Cancel": DM_DROPNOTIFY with no target;
 *   picks up again and clicks "Drop": DM_DROP with DO_MOVE on the target
 *   and DM_DROPNOTIFY naming it;
 *   closes the window with Alt+F4. Before it ends, the program starts two
 *   lazy drags of its own and checks that each ends when what it needs
 *   goes (code review 2026-12-08): one from a window it then destroys,
 *   one whose DRAGINFO it then frees.
 *
 * Each check is written to stdout:
 *
 *   pm_lazydrag_test: <name>: ok
 *   pm_lazydrag_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_lazydrag_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_WINSTDDRAG
#include <os2.h>
#include <string.h>

#define ID_CANCEL 10
#define ID_DROP   11

static HAB  hab;
static HWND frame, client, target;
static int  n_checks = 0;
static int  n_passed = 0;

/* The source's side. */
static PDRAGINFO pd = NULL;
static ULONG     n_items = 0;
static int       n_pickups = 0;
static LONG      pickup_x = -1, pickup_y = -1;
static int       lazy_ok = 0, lazy_fail = 0;
static ULONG     status_lazy = 0;
static int       n_notify = 0;
static HWND      notify_target[3] = { (HWND)-1, (HWND)-1, (HWND)-1 };
static int       notify_right_info = 0, freed = 0;
static int       cancel_ok = -1, lazydrop_ok = -1;
static ULONG     status_after = 99;
/* The target's side. */
static int       n_over = 0, over_items = 0, over_access = 0;
static int       n_moves = 0;
static int       n_drop = 0;
static USHORT    drop_op[2] = { 0, 0 };
static ULONG     drop_items = 0;
static int       drop_inside = 0;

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
    char *p = append_str( append_str( line, "pm_lazydrag_test: " ), what );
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

/* Item `i` of the drag set, named `name`. */
static void set_item( ULONG i, PSZ name )
{
    DRAGITEM di;
    memset( &di, 0, sizeof( di ) );
    di.hwndItem = client;
    di.ulItemID = i + 1;
    di.hstrType = DrgAddStrHandle( "Plain Text" );
    di.hstrRMF = DrgAddStrHandle( "<DRM_SHAREDMEM,DRF_TEXT>" );
    di.hstrContainerName = DrgAddStrHandle( "C:\\" );
    di.hstrSourceName = DrgAddStrHandle( name );
    di.hstrTargetName = DrgAddStrHandle( name );
    di.fsSupportedOps = DO_COPYABLE | DO_MOVEABLE;
    DrgSetDragitem( pd, &di, sizeof( di ), i );
}

/* WM_PICKUP: one more object in the drag set; the drag (re)started. */
static void pickup( MPARAM mp1 )
{
    if( n_pickups++ == 0 ) {
        pickup_x = SHORT1FROMMP( mp1 );
        pickup_y = SHORT2FROMMP( mp1 );
    }
    if( pd == NULL ) {
        pd = DrgAllocDraginfo( 1 );
        n_items = 0;
    } else {
        pd = DrgReallocDraginfo( pd, n_items + 1 );
    }
    if( pd == NULL ) return;
    set_item( n_items, n_items == 0 ? "one.txt" : "two.txt" );
    n_items++;
    if( DrgLazyDrag( client, pd, NULL, 0, NULL ) ) lazy_ok++; else lazy_fail++;
    status_lazy = DrgQueryDragStatus();
}

/* A lazy drag ends with its source window and with its DRAGINFO. */
static void cleanup_checks( void )
{
    PDRAGINFO p = DrgAllocDraginfo( 1 );
    HWND      src = WinCreateWindow( client, WC_STATIC, "", 0, 0, 0, 10, 10, client, HWND_TOP, 99, NULL, NULL );
    check( "a lazy drag from a window", DrgLazyDrag( src, p, NULL, 0, NULL ), TRUE );
    check( "... runs", (LONG)DrgQueryDragStatus(), DGS_LAZYDRAGINPROGRESS );
    WinDestroyWindow( src );
    check( "... ends when the window is destroyed", (LONG)DrgQueryDragStatus(), 0 );
    DrgFreeDraginfo( p );
    p = DrgAllocDraginfo( 1 );
    check( "a lazy drag whose DRAGINFO is freed", DrgLazyDrag( client, p, NULL, 0, NULL ), TRUE );
    check( "... ends with it", DrgFreeDraginfo( p ) && DrgQueryDragStatus() == 0, TRUE );
}

static void final_checks( void )
{
    check( "WM_PICKUP for each Alt+button 2", n_pickups, 4 );
    check( "... its mp1 the pointer in the window: x", pickup_x, 50 );
    check( "... and y", pickup_y, 150 );
    check( "DrgLazyDrag returned TRUE each time", lazy_ok, 4 );
    check( "... never FALSE", lazy_fail, 0 );
    check( "DrgQueryDragStatus during it", (LONG)status_lazy, DGS_LAZYDRAGINPROGRESS );
    check( "the target got DM_DRAGOVER", n_over > 0, TRUE );
    check( "... its DRAGINFO readable", over_access, TRUE );
    check( "... the drag set of two", over_items, 2 );
    check( "the pointer stayed free: WM_MOUSEMOVE reached the target", n_moves > 0, TRUE );
    check( "Ctrl+button 2 dropped there: DM_DROP", n_drop, 2 );
    check( "... with DO_COPY", drop_op[0], DO_COPY );
    check( "... both items", (LONG)drop_items, 2 );
    check( "... xDrop / yDrop in the target", drop_inside, TRUE );
    check( "DrgLazyDrop's drop: DO_MOVE", drop_op[1], DO_MOVE );
    check( "DM_DROPNOTIFY to the source after each end", n_notify, 3 );
    check( "... naming the target after the drop", notify_target[0] == target, TRUE );
    check( "... no target after DrgCancelLazyDrag", notify_target[1] == NULLHANDLE, TRUE );
    check( "... the target after DrgLazyDrop", notify_target[2] == target, TRUE );
    check( "... with the drag's DRAGINFO", notify_right_info, 3 );
    check( "the source freed each DRAGINFO", freed, 3 );
    check( "DrgCancelLazyDrag", cancel_ok, TRUE );
    check( "DrgLazyDrop", lazydrop_ok, TRUE );
    check( "no drag in progress afterwards", (LONG)status_after, 0 );
}

static MRESULT EXPENTRY TargetProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinQueryWindowRect( hwnd, &r );
        WinFillRect( hps, &r, CLR_WHITE );
        WinEndPaint( hps );
        return 0;
    }
    case WM_MOUSEMOVE:
        n_moves++;
        break;
    case DM_DRAGOVER:
        n_over++;
        over_access = DrgAccessDraginfo( (PDRAGINFO)mp1 );
        over_items = DrgQueryDragitemCount( (PDRAGINFO)mp1 );
        return MRFROM2SHORT( DOR_DROP, DO_COPY );
    case DM_DROP: {
        PDRAGINFO p = (PDRAGINFO)mp1;
        SWP       swp;
        POINTL    pt;
        DrgAccessDraginfo( p );
        if( n_drop < 2 ) drop_op[n_drop] = p->usOperation;
        if( n_drop == 0 ) {
            drop_items = DrgQueryDragitemCount( p );
            WinQueryWindowPos( hwnd, &swp );
            pt.x = p->xDrop;
            pt.y = p->yDrop;
            WinMapWindowPoints( HWND_DESKTOP, hwnd, &pt, 1 );
            drop_inside = pt.x >= 0 && pt.x < swp.cx && pt.y >= 0 && pt.y < swp.cy;
        }
        n_drop++;
        return 0;
    }
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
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
    case WM_PICKUP:
        pickup( mp1 );
        return (MRESULT)TRUE;
    case DM_DRAGOVER:
        /* The source takes no drop of its own. */
        return MRFROM2SHORT( DOR_NODROP, 0 );
    case DM_DROPNOTIFY:
        if( n_notify < 3 ) notify_target[n_notify] = (HWND)mp2;
        if( (PDRAGINFO)mp1 == pd ) notify_right_info++;
        n_notify++;
        /* The source frees it when the target is another window. */
        if( (HWND)mp2 != hwnd && DrgFreeDraginfo( (PDRAGINFO)mp1 ) ) freed++;
        pd = NULL;
        n_items = 0;
        return 0;
    case WM_COMMAND:
        if( SHORT1FROMMP( mp1 ) == ID_CANCEL ) {
            cancel_ok = DrgCancelLazyDrag();
        } else if( SHORT1FROMMP( mp1 ) == ID_DROP ) {
            POINTL pt;
            pt.x = 60;
            pt.y = 75;
            WinMapWindowPoints( target, HWND_DESKTOP, &pt, 1 );
            lazydrop_ok = DrgLazyDrop( target, DO_MOVE, &pt );
        }
        return 0;
    case WM_CLOSE:
        status_after = DrgQueryDragStatus();
        final_checks();
        cleanup_checks();
        WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

int main( void )
{
    HMQ   hmq;
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER;
    char  line[48];

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "LazyDragTest", ClientProc, CS_SIZEREDRAW, 0 );
    WinRegisterClass( hab, "LazyTarget", TargetProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "LazyDragTest",
                                "Lazy drag", WS_VISIBLE, NULLHANDLE, 0, &client );
    WinSetWindowPos( frame, HWND_TOP, 100, 200, 400, 300, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    target = WinCreateWindow( client, "LazyTarget", "Target", WS_VISIBLE,
                              250, 50, 120, 150, client, HWND_TOP, 1, NULL, NULL );
    WinCreateWindow( client, WC_BUTTON, "Cancel", WS_VISIBLE | BS_PUSHBUTTON,
                     20, 20, 80, 30, client, HWND_TOP, ID_CANCEL, NULL, NULL );
    WinCreateWindow( client, WC_BUTTON, "Drop", WS_VISIBLE | BS_PUSHBUTTON,
                     110, 20, 80, 30, client, HWND_TOP, ID_DROP, NULL, NULL );

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    WinDestroyWindow( frame );
    append_str( append_long( append_str( append_long( append_str( line, "pm_lazydrag_test: done " ),
                n_passed ), "/" ), n_checks ), "\r\n" );
    write_stdout( line );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
