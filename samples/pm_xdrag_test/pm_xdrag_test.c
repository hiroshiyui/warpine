/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_xdrag_test.c - drag and drop between programs, under Warpine
 * (ADR-0057)
 *
 * The program starts itself again as a child (the argument "child" in
 * pib_pchcmd, never in argv). The parent shows "Drag A" at the left, the
 * child "Drag B" at the right; the child publishes its windows in named
 * shared memory. The GUI script then drags with button 2 from A's client
 * to B's client. A's WM_BEGINDRAG makes one item ("Plain Text",
 * <DRM_OS2FILE,DRF_TEXT>, "hello.txt") and calls DrgDrag, which:
 *
 *   - sends DM_DRAGOVER to A's own client first (A answers DOR_NODROP),
 *     then DM_DRAGLEAVE when the pointer leaves it;
 *   - sends DM_DRAGOVER to B's client, in the other program: B reads the
 *     DRAGINFO, chooses the pointer of the drag (DrgSetDragPointer) and gets
 *     a space to draw in (DrgGetPS) (DrgAccessDraginfo, the item, its type, RMF and source name
 *     through the session's string handles, hwndSource another process's
 *     window) and answers DOR_DROP;
 *   - on the release sends DM_DROP to B, which asks A to render the item:
 *     DrgSendTransferMsg(DM_RENDER) with a DRAGTRANSFER, run by A's
 *     dragging thread while it waits for B's answer; B then frees the
 *     DRAGTRANSFER, deletes the item's string handles and frees its
 *     access to the DRAGINFO;
 *   - returns B's client to A, which frees the DRAGINFO.
 *
 * A second drag from A to B, with F1 pressed over B, asks for drop help:
 * DrgDrag returns NULLHANDLE and B, in the other program, is posted
 * DM_DROPHELP with the drag's DRAGINFO, which it can still read after A
 * freed it; WinDefWindowProc frees it there.
 *
 * In the first drop B also asks A to discard what was dragged
 * (DM_DISCARDOBJECT, as the Trash Bin does) and to print it
 * (DM_PRINTOBJECT, as a printer object does): A reads the DRAGINFO, and
 * the PRINTDEST at its own width.
 *
 * A third drag is DrgDragFiles' with fSourceRender: B takes files into
 * C:\XIN (DrgAcceptDroppedFiles), its DM_RENDER reaches A's drag, A is sent
 * DM_RENDERFILE and makes the file, and both hear DM_DRAGFILECOMPLETE.
 *
 * Each check is written to stdout:
 *
 *   pm_xdrag_test: <name>: ok
 *   pm_xdrag_test: <name>: FAIL got <value> want <value>
 *
 * followed by "pm_xdrag_test: done <passed>/<total>".
 *
 * With a file name as its argument, the parent starts that program of its
 * own directory as the child in place of itself: a build of this sample at
 * the other width (pm_xdrag_test_we.exe, `make we`, round nine follow-ups),
 * so the DRAGTRANSFER B allocates for DM_RENDER is of the other width than
 * A, which reads it at its own.
 */
#define INCL_WIN
#define INCL_WINSTDDRAG
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <string.h>
#include <stdio.h>

#define SHARED_NAME "\\SHAREMEM\\WARPINE_XDRAG"
#define ID_POLL     1
#define POLL_MS     100
#define WAIT_POLLS  50            /* 5 s for anything asynchronous */
#define DRAG_POLLS  250           /* the drag waits for the script */
#define TYPE        "Plain Text"
#define RMF         "<DRM_OS2FILE,DRF_TEXT>"
#define SOURCE_NAME "hello.txt"
#define RENDER_TO   "C:\\target.txt"
#define PRINTER     "PDF"
#define FILE_SOURCE "C:\\XSOURCE.TXT"
#define FILE_TARGET "C:\\XIN\\XSOURCE.TXT"
#define FILE_TEXT   "made by the source"
#define PREPARED    0x1234        /* what the source's DM_RENDERPREPARE writes */

typedef struct {
    ULONG child_frame;
    ULONG child_client;
    LONG  child_ready;
    LONG  stop;
    LONG  child_done;
    /* What B saw at its first DM_DRAGOVER. */
    LONG  over_count;
    LONG  over_access;
    LONG  over_items;
    LONG  over_type;
    LONG  over_rmf;
    char  over_name[32];
    LONG  over_source_foreign;
    LONG  over_in_send;
    LONG  over_pointer;
    LONG  over_ps;
    LONG  over_status;
    /* At DM_DROP. */
    LONG  dropped;
    LONG  drop_inside;
    LONG  render_reply;
    LONG  transfer_freed;
    LONG  info_freed;
    /* At DM_DROPHELP. */
    LONG  help_count;
    LONG  help_access;
    LONG  help_items;
    LONG  help_source_foreign;
    LONG  help_posted;
    /* DM_RENDERPREPARE before DM_RENDER (round nine follow-ups). */
    LONG  prepare_reply;
    ULONG prepare_info;
    /* DM_DISCARDOBJECT's and DM_PRINTOBJECT's answers. */
    LONG  discard_reply;
    LONG  print_reply;
    /* The third drag: B takes files, and what it heard. */
    LONG  taking;
    LONG  file_flags;
} SHARED;

static HAB     hab;
static HWND    frame, client;
static SHARED *sh;
static int     is_child;
static int     step = 0;
static int     waited = 0;
static int     n_checks = 0, n_passed = 0;
/* The parent's side of the drag. */
static int     dragged = 0;
static HWND    drag_target = NULLHANDLE;
static LONG    notified = 0;
static LONG    own_over = 0, own_leave = 0;
static LONG    render_seen = 0, render_names = 0, render_in_send = 0;
static ULONG   free_ok = 0, status_after = 1, type_len_after = 99;
/* The second drag, ended by F1. */
static int     help_dragged = 0;
static HWND    help_target = (HWND)1;
static ULONG   help_free_ok = 0, help_status_after = 1;

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void report( const char *what, BOOL ok, const char *got, const char *want )
{
    char line[200];
    if( ok ) {
        sprintf( line, "pm_xdrag_test: %s: ok\r\n", what );
        n_passed++;
    } else {
        sprintf( line, "pm_xdrag_test: %s: FAIL got %s want %s\r\n", what, got, want );
    }
    write_stdout( line );
    n_checks++;
}

static void check( const char *what, LONG got, LONG want )
{
    char g[16], w[16];
    sprintf( g, "%ld", (long)got );
    sprintf( w, "%ld", (long)want );
    report( what, got == want, g, w );
}

static void check_str( const char *what, const char *got, const char *want )
{
    report( what, strcmp( got, want ) == 0, got[0] ? got : "(nothing)", want );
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

static ULONG own_pid( void )
{
    PTIB ptib;
    PPIB ppib;
    DosGetInfoBlocks( &ptib, &ppib );
    return ppib->pib_ulpid;
}

/* The child: this program again, or `other` of its directory. */
static APIRET start_child( const char *other )
{
    PTIB        ptib;
    PPIB        ppib;
    char        me[CCHMAXPATH], args[CCHMAXPATH + 16];
    RESULTCODES res;
    int         n;
    char       *slash;

    DosGetInfoBlocks( &ptib, &ppib );
    if( DosQueryModuleName( ppib->pib_hmte, sizeof( me ), me ) != NO_ERROR ) return 1;
    while( *other == ' ' ) other++;
    if( other[0] != '\0' ) {
        slash = strrchr( me, '\\' );
        if( slash == NULL || strlen( other ) >= sizeof( me ) - (size_t)( slash + 1 - me ) ) return 1;
        strcpy( slash + 1, other );
    }
    memset( args, 0, sizeof( args ) );
    strcpy( args, me );
    n = strlen( me ) + 1;
    strcpy( args + n, "child" );
    return DosExecPgm( NULL, 0, EXEC_ASYNC, (PSZ)args, NULL, &res, (PSZ)me );
}

static void finish( void )
{
    WinStopTimer( hab, client, ID_POLL );
    WinPostMsg( client, WM_QUIT, 0, 0 );
}

/* A's WM_BEGINDRAG: one item, dragged until the drop. */
static void begin_drag( HWND hwnd )
{
    PDRAGINFO pdinfo;
    DRAGITEM  item;
    DRAGIMAGE img;
    HSTR      htype;

    pdinfo = DrgAllocDraginfo( 1 );
    if( pdinfo == NULL ) return;
    memset( &item, 0, sizeof( item ) );
    item.hwndItem          = hwnd;
    item.ulItemID          = 1;
    item.hstrType          = htype = DrgAddStrHandle( TYPE );
    item.hstrRMF           = DrgAddStrHandle( RMF );
    item.hstrContainerName = DrgAddStrHandle( "C:\\" );
    item.hstrSourceName    = DrgAddStrHandle( SOURCE_NAME );
    item.hstrTargetName    = DrgAddStrHandle( SOURCE_NAME );
    item.fsSupportedOps    = DO_COPYABLE;
    DrgSetDragitem( pdinfo, &item, sizeof( item ), 0 );
    memset( &img, 0, sizeof( img ) );
    img.cb     = sizeof( img );
    img.hImage = WinQuerySysPointer( HWND_DESKTOP, SPTR_FILE, FALSE );
    img.fl     = DRG_ICON;
    dragged = 1;
    drag_target = DrgDrag( hwnd, pdinfo, &img, 1, VK_ENDDRAG, NULL );
    status_after = DrgQueryDragStatus();
    /* B deleted the item's handles: the session's strings are gone. */
    type_len_after = DrgQueryStrNameLen( htype );
    free_ok = DrgFreeDraginfo( pdinfo );
}

/* A's second WM_BEGINDRAG: dragged until F1 asks for drop help. */
static void begin_help_drag( HWND hwnd )
{
    PDRAGINFO pdinfo;
    DRAGITEM  item;
    DRAGIMAGE img;

    pdinfo = DrgAllocDraginfo( 1 );
    if( pdinfo == NULL ) return;
    memset( &item, 0, sizeof( item ) );
    item.hwndItem          = hwnd;
    item.ulItemID          = 2;
    item.hstrType          = DrgAddStrHandle( TYPE );
    item.hstrRMF           = DrgAddStrHandle( RMF );
    item.hstrContainerName = DrgAddStrHandle( "C:\\" );
    item.hstrSourceName    = DrgAddStrHandle( "help.txt" );
    item.hstrTargetName    = DrgAddStrHandle( "help.txt" );
    item.fsSupportedOps    = DO_COPYABLE;
    DrgSetDragitem( pdinfo, &item, sizeof( item ), 0 );
    memset( &img, 0, sizeof( img ) );
    img.cb     = sizeof( img );
    img.hImage = WinQuerySysPointer( HWND_DESKTOP, SPTR_FILE, FALSE );
    img.fl     = DRG_ICON;
    help_dragged = 1;
    help_target = DrgDrag( hwnd, pdinfo, &img, 1, VK_ENDDRAG, NULL );
    help_status_after = DrgQueryDragStatus();
    help_free_ok = DrgFreeDraginfo( pdinfo );
}

/* The third WM_BEGINDRAG: a file A makes when B asks for it. */
static int  file_dragged = 0, render_file_ok = 0;
static LONG source_flags = 0;

static void begin_file_drag( HWND hwnd )
{
    PCSZ files[1];
    files[0] = FILE_SOURCE;
    file_dragged = 1;
    DrgDragFiles( hwnd, files, NULL, NULL, 1, NULLHANDLE, VK_ENDDRAG, TRUE, 0 );
}

/* A's DM_RENDERFILE: the file written where B wants it. */
static MRESULT render_file( PRENDERFILE prf )
{
    char  source[64], target[64];
    HFILE f;
    ULONG action, n;

    source[0] = target[0] = '\0';
    DrgQueryStrName( prf->hstrSource, sizeof( source ), source );
    DrgQueryStrName( prf->hstrTarget, sizeof( target ), target );
    render_file_ok = strcmp( source, FILE_SOURCE ) == 0 && strcmp( target, FILE_TARGET ) == 0;
    if( DosOpen( target, &f, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                 OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL ) != NO_ERROR ) return (MRESULT)FALSE;
    DosWrite( f, FILE_TEXT, strlen( FILE_TEXT ), &n );
    DosClose( f );
    WinPostMsg( prf->hwndDragFiles, DM_FILERENDERED, MPFROMP( prf ), MPFROMLONG( TRUE ) );
    return (MRESULT)TRUE;
}

/* A's DM_DISCARDOBJECT: it does it itself, when it can read what. */
static ULONG discard( PDRAGINFO pdinfo )
{
    char name[32];
    name[0] = '\0';
    DrgQueryStrName( DrgQueryDragitemPtr( pdinfo, 0 )->hstrSourceName, sizeof( name ), name );
    return DrgQueryDragitemCount( pdinfo ) == 1 && strcmp( name, SOURCE_NAME ) == 0 ? DRR_SOURCE : 0;
}

/* A's DM_PRINTOBJECT: stops the drop, when it can read which printer. */
static ULONG print( PDRAGITEM item, PPRINTDEST dest )
{
    PSZ *fields = (PSZ *)dest->pdopData;
    return item->ulItemID == 1 && dest->cb == sizeof( *dest ) && dest->lType == OD_QUEUED && dest->lCount == 2
           && strcmp( dest->pszPrinter, PRINTER ) == 0 && strcmp( dest->pszToken, "*" ) == 0
           && strcmp( fields[0], PRINTER ) == 0 && strcmp( fields[1], "" ) == 0 ? DRR_ABORT : 0;
}

/* B's drop: A asked to discard and to print what it dragged. The printer's
 * description lies behind SHARED, below 4 GB as a message's pointer must. */
static void ask_for_more( PDRAGINFO pdinfo, PDRAGITEM item )
{
    PRINTDEST *dest = (PRINTDEST *)( sh + 1 );
    PSZ       *fields = (PSZ *)( dest + 1 );
    char      *text = (char *)( fields + 2 );

    sh->discard_reply = LONGFROMMR( DrgSendTransferMsg( pdinfo->hwndSource, DM_DISCARDOBJECT, (MPARAM)pdinfo, 0 ) );
    memset( dest, 0, sizeof( *dest ) );
    dest->cb         = sizeof( *dest );
    dest->lType      = OD_QUEUED;
    dest->pszPrinter = fields[0] = strcpy( text, PRINTER );
    dest->pszToken   = strcpy( text + 8, "*" );
    fields[1]        = text + 9;
    dest->lCount     = 2;
    dest->pdopData   = (PDEVOPENDATA)fields;
    sh->print_reply = LONGFROMMR( DrgSendTransferMsg( pdinfo->hwndSource, DM_PRINTOBJECT, (MPARAM)item, (MPARAM)dest ) );
}

/* B's DM_DROPHELP: the DRAGINFO is still readable here. */
static void drop_help( PDRAGINFO pdinfo )
{
    PID pid = 0;
    TID tid = 0;

    sh->help_access = DrgAccessDraginfo( pdinfo );
    if( sh->help_access ) {
        sh->help_items = DrgQueryDragitemCount( pdinfo );
        WinQueryWindowProcess( pdinfo->hwndSource, &pid, &tid );
        sh->help_source_foreign = pid != 0 && pid != own_pid();
    }
    sh->help_posted = !WinInSendMsg( hab );
    sh->help_count++;
}

/* A's DM_RENDER from B: the DRAGTRANSFER names what to render. */
static MRESULT render( PDRAGTRANSFER pdxfer )
{
    char to[64], from[64];

    render_seen++;
    render_in_send = WinInSendMsg( hab );
    to[0] = from[0] = '\0';
    DrgQueryStrName( pdxfer->hstrRenderToName, sizeof( to ), to );
    DrgQueryStrName( pdxfer->pditem->hstrSourceName, sizeof( from ), from );
    render_names = strcmp( to, RENDER_TO ) == 0 && strcmp( from, SOURCE_NAME ) == 0;
    return (MRESULT)TRUE;
}

/* B's first DM_DRAGOVER: what the DRAGINFO from the other program holds. */
static void look_at( PDRAGINFO pdinfo )
{
    PDRAGITEM item;
    PID       pid = 0;
    TID       tid = 0;
    HPS       hps;

    sh->over_access = DrgAccessDraginfo( pdinfo );
    sh->over_items  = DrgQueryDragitemCount( pdinfo );
    item = DrgQueryDragitemPtr( pdinfo, 0 );
    if( item == NULL ) return;
    sh->over_type = DrgVerifyType( item, TYPE );
    sh->over_rmf  = DrgVerifyRMF( item, "DRM_OS2FILE", NULL );
    DrgQueryStrName( item->hstrSourceName, sizeof( sh->over_name ), sh->over_name );
    WinQueryWindowProcess( pdinfo->hwndSource, &pid, &tid );
    sh->over_source_foreign = pid != 0 && pid != own_pid();
    sh->over_in_send = WinInSendMsg( hab );
    sh->over_status = (LONG)DrgQueryDragStatus();
    sh->over_pointer = DrgSetDragPointer( pdinfo, WinQuerySysPointer( HWND_DESKTOP, SPTR_FILE, FALSE ) );
    hps = DrgGetPS( client );
    sh->over_ps = hps != NULLHANDLE && DrgReleasePS( hps );
}

/* B's DM_DROP: ask the source to render the item, then let go. */
static void drop( HWND hwnd, PDRAGINFO pdinfo )
{
    PDRAGITEM     item;
    PDRAGTRANSFER pdxfer;
    SWP           swp;

    DrgAccessDraginfo( pdinfo );
    WinQueryWindowPos( frame, &swp );
    sh->drop_inside = pdinfo->xDrop >= swp.x && pdinfo->xDrop < swp.x + swp.cx
                   && pdinfo->yDrop >= swp.y && pdinfo->yDrop < swp.y + swp.cy;
    item = DrgQueryDragitemPtr( pdinfo, 0 );
    pdxfer = DrgAllocDragtransfer( 1 );
    if( item != NULL && pdxfer != NULL ) {
        pdxfer->hwndClient       = hwnd;
        pdxfer->pditem           = item;
        pdxfer->hstrSelectedRMF  = DrgAddStrHandle( RMF );
        pdxfer->hstrRenderToName = DrgAddStrHandle( RENDER_TO );
        pdxfer->usOperation      = DO_COPY;
        /* The source prepares first: what it writes in the record comes
         * back here, whatever the two programs' widths. */
        sh->prepare_reply = LONGFROMMR( DrgSendTransferMsg( pdinfo->hwndSource, DM_RENDERPREPARE, (MPARAM)pdxfer, 0 ) );
        sh->prepare_info = pdxfer->ulTargetInfo;
        sh->render_reply = LONGFROMMR( DrgSendTransferMsg( pdinfo->hwndSource, DM_RENDER, (MPARAM)pdxfer, 0 ) );
        DrgDeleteStrHandle( pdxfer->hstrSelectedRMF );
        DrgDeleteStrHandle( pdxfer->hstrRenderToName );
        sh->transfer_freed = DrgFreeDragtransfer( pdxfer );
        ask_for_more( pdinfo, item );
    }
    DrgDeleteDraginfoStrHandles( pdinfo );
    sh->info_freed = DrgFreeDraginfo( pdinfo );
    sh->dropped = 1;
}

static BOOL made_file( void )
{
    HFILE f;
    ULONG action, got = 0;
    char  text[32];
    memset( text, 0, sizeof( text ) );
    if( DosOpen( FILE_TARGET, &f, &action, 0, FILE_NORMAL, OPEN_ACTION_FAIL_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                 OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL ) != NO_ERROR ) return FALSE;
    DosRead( f, text, sizeof( text ) - 1, &got );
    DosClose( f );
    return strcmp( text, FILE_TEXT ) == 0;
}

/* The parent's steps, one poll at a time. */
static void parent_poll( void )
{
    waited++;
    switch( step ) {
    case 0:                                     /* the child is up */
        if( !sh->child_ready ) {
            if( waited > WAIT_POLLS ) {
                check( "the child ran", sh->child_ready, 1 );
                finish();
            }
            return;
        }
        step = 1;
        waited = 0;
        return;
    case 1:                                     /* the script drags from A to B */
        if( !( dragged && sh->dropped ) && waited <= DRAG_POLLS ) return;
        check( "DrgDrag returned the other program's window", drag_target == (HWND)sh->child_client, TRUE );
        check( "  the source's client got DM_DRAGOVER first", own_over > 0, TRUE );
        check( "  and DM_DRAGLEAVE when the pointer left it", own_leave > 0, TRUE );
        check( "the other program got DM_DRAGOVER", sh->over_count > 0, TRUE );
        check( "  DrgAccessDraginfo on the source's DRAGINFO", sh->over_access, TRUE );
        check( "  DrgQueryDragitemCount", sh->over_items, 1 );
        check( "  DrgVerifyType", sh->over_type, TRUE );
        check( "  DrgVerifyRMF", sh->over_rmf, TRUE );
        check_str( "  DrgQueryStrName of the source's handle", sh->over_name, SOURCE_NAME );
        check( "  hwndSource is another process's window", sh->over_source_foreign, TRUE );
        check( "  sent from another program (WinInSendMsg)", sh->over_in_send, TRUE );
        check( "  DrgQueryDragStatus there", sh->over_status, DGS_DRAGINPROGRESS );
        check( "  DrgSetDragPointer there", sh->over_pointer, TRUE );
        check( "  DrgGetPS there", sh->over_ps, TRUE );
        check( "  its answer reached the source (DM_DRAGOVERNOTIFY)", notified, TRUE );
        check( "the other program got DM_DROP", sh->dropped, 1 );
        check( "  xDrop / yDrop lie in its frame", sh->drop_inside, TRUE );
        check( "DM_RENDER from the target ran while DrgDrag waited", render_seen, 1 );
        check( "  its DRAGTRANSFER names the item and the target file", render_names, TRUE );
        check( "  WinInSendMsg", render_in_send, TRUE );
        check( "  DrgSendTransferMsg returned the source's reply", sh->render_reply, TRUE );
        check( "DM_RENDERPREPARE's answer and what the source wrote came back",
               sh->prepare_reply == TRUE && sh->prepare_info == PREPARED, TRUE );
        check( "DM_DISCARDOBJECT: the source reads the DRAGINFO and answers", sh->discard_reply, DRR_SOURCE );
        check( "DM_PRINTOBJECT: it reads the item and the PRINTDEST", sh->print_reply, DRR_ABORT );
        check( "the target freed the DRAGTRANSFER", sh->transfer_freed, TRUE );
        check( "the target freed its access to the DRAGINFO", sh->info_freed, TRUE );
        check( "the item's string handles are gone for the source too", (LONG)type_len_after, 0 );
        check( "DrgQueryDragStatus after the drop", (LONG)status_after, 0 );
        check( "the source freed the DRAGINFO", (LONG)free_ok, TRUE );
        step = 2;
        waited = 0;
        return;
    case 2:                                     /* the script drags again, F1 over B */
        if( !( help_dragged && sh->help_count ) && waited <= DRAG_POLLS ) return;
        check( "drag 2 (F1 over the other program) returns NULLHANDLE", help_target == NULLHANDLE, TRUE );
        check( "DrgQueryDragStatus after drop help", (LONG)help_status_after, 0 );
        check( "the source freed the DRAGINFO", (LONG)help_free_ok, TRUE );
        check( "the other program got DM_DROPHELP", sh->help_count, 1 );
        check( "  posted, not sent", sh->help_posted, TRUE );
        check( "  DrgAccessDraginfo on the source's DRAGINFO", sh->help_access, TRUE );
        check( "  DrgQueryDragitemCount", sh->help_items, 1 );
        check( "  hwndSource is another process's window", sh->help_source_foreign, TRUE );
        sh->taking = 1;
        step = 3;
        waited = 0;
        return;
    case 3:                                     /* the script drags a third time */
        if( !( source_flags && sh->file_flags ) && waited <= DRAG_POLLS ) return;
        check( "DrgDragFiles: DM_RENDERFILE names both files", render_file_ok, TRUE );
        check( "  the target's DM_DRAGFILECOMPLETE", sh->file_flags, DF_SUCCESSFUL );
        check( "  the source's", source_flags, DF_SUCCESSFUL | DF_SOURCE );
        check( "  the file the source made is there", made_file(), TRUE );
        sh->stop = 1;
        step = 4;
        waited = 0;
        return;
    case 4:                                     /* the child ends */
        if( !sh->child_done && waited <= WAIT_POLLS ) return;
        check( "the child ended", sh->child_done, 1 );
        finish();
        return;
    }
}

MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    /* The third drag is the default procedure's, in B. */
    if( is_child && sh->taking && ( msg == DM_DRAGOVER || msg == DM_DRAGLEAVE || msg == DM_DROP ) )
        return WinDefWindowProc( hwnd, msg, mp1, mp2 );
    switch( msg ) {
    case DM_RENDERFILE:
        return render_file( (PRENDERFILE)mp1 );
    case DM_DRAGFILECOMPLETE:
        if( is_child ) sh->file_flags = SHORT1FROMMP( mp2 );
        else source_flags = SHORT1FROMMP( mp2 );
        return 0;
    case DM_DISCARDOBJECT:
        return (MRESULT)( is_child ? 0 : discard( (PDRAGINFO)mp1 ) );
    case DM_PRINTOBJECT:
        return (MRESULT)( is_child ? 0 : print( (PDRAGITEM)mp1, (PPRINTDEST)mp2 ) );
    case WM_BEGINDRAG:
        if( !is_child && !dragged ) begin_drag( hwnd );
        else if( !is_child && step == 2 && !help_dragged ) begin_help_drag( hwnd );
        else if( !is_child && step == 3 && !file_dragged ) begin_file_drag( hwnd );
        return (MRESULT)TRUE;
    case DM_DRAGOVER:
        if( !is_child ) {
            own_over++;
            return MRFROM2SHORT( DOR_NODROP, DO_COPY );
        }
        if( sh->over_count++ == 0 ) {
            look_at( (PDRAGINFO)mp1 );
            /* Its access freed, as a target does at the end of each
             * message: the source gives it anew for the next one. */
            DrgFreeDraginfo( (PDRAGINFO)mp1 );
        }
        return MRFROM2SHORT( DOR_DROP, DO_COPY );
    case DM_DRAGOVERNOTIFY:                     /* only B accepts */
        if( !is_child && SHORT1FROMMP( mp2 ) == DOR_DROP ) notified = 1;
        return 0;
    case DM_DRAGLEAVE:
        if( !is_child ) own_leave++;
        return 0;
    case DM_DROP:
        if( is_child ) drop( hwnd, (PDRAGINFO)mp1 );
        return 0;
    case DM_DROPHELP:
        if( is_child ) drop_help( (PDRAGINFO)mp1 );
        return WinDefWindowProc( hwnd, msg, mp1, mp2 );
    case DM_RENDERPREPARE:
        if( is_child ) return (MRESULT)FALSE;
        ( (PDRAGTRANSFER)mp1 )->ulTargetInfo = PREPARED;
        return (MRESULT)TRUE;
    case DM_RENDER:
        if( !is_child ) return render( (PDRAGTRANSFER)mp1 );
        return (MRESULT)FALSE;

    case WM_TIMER:
        if( SHORT1FROMMP( mp1 ) != ID_POLL ) break;
        if( !is_child ) {
            parent_poll();
        } else if( sh->stop ) {
            sh->child_done = 1;
            WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        } else if( sh->taking == 1 ) {          /* from here on B takes files */
            DosCreateDir( "C:\\XIN", NULL );
            DrgAcceptDroppedFiles( hwnd, "C:\\XIN", NULL, DO_COPY, 0 );
            sh->taking = 2;
        }
        return 0;

    case WM_PAINT: {
        RECTL rc;
        HPS hps = WinBeginPaint( hwnd, NULLHANDLE, &rc );
        WinFillRect( hps, &rc, is_child ? CLR_WHITE : CLR_PALEGRAY );
        WinEndPaint( hps );
        return 0;
    }
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

int main( void )
{
    HMQ   hmq;
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_TASKLIST;
    char  line[64];
    PVOID mem;

    is_child = strcmp( arguments(), "child" ) == 0;
    if( is_child ) {
        if( DosGetNamedSharedMem( &mem, (PSZ)SHARED_NAME, PAG_READ | PAG_WRITE ) != NO_ERROR ) return 2;
    } else {
        if( DosAllocSharedMem( &mem, (PSZ)SHARED_NAME, sizeof( SHARED ) + 128,
                               PAG_COMMIT | PAG_READ | PAG_WRITE ) != NO_ERROR ) return 2;
        memset( mem, 0, sizeof( SHARED ) );
    }
    sh = (SHARED *)mem;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "XDragTest", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, "XDragTest",
                                is_child ? "Drag B" : "Drag A", 0, NULLHANDLE, 0, &client );
    WinSetWindowPos( frame, HWND_TOP, is_child ? 500 : 40, 400, 300, 200,
                     SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    WinStartTimer( hab, client, ID_POLL, POLL_MS );
    if( is_child ) {
        sh->child_frame = frame;
        sh->child_client = client;
        sh->child_ready = 1;
    } else if( start_child( arguments() ) != NO_ERROR ) {
        write_stdout( "pm_xdrag_test: cannot start the child\r\n" );
    }

    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) )
        WinDispatchMsg( hab, &qmsg );

    if( !is_child ) {
        sprintf( line, "pm_xdrag_test: done %d/%d\r\n", n_passed, n_checks );
        write_stdout( line );
    }
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
