/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_clipshare_test.c - the clipboard belongs to the session (ADR-0249,
 * decision 5).
 *
 * The program starts itself again as a second one (the argument "second"
 * in pib_pchcmd), which does what the first asks of it in named shared
 * memory:
 *
 *   - a long text, a bitmap and a format of the program's own reach the
 *     other program;
 *   - data promised for later is asked for with WM_RENDERFMT when it is
 *     read, and with WM_RENDERALLFMTS before its owner goes;
 *   - WinOpenClipbrd waits until the other has closed it, and runs what is
 *     sent to the thread meanwhile;
 *   - the owner is sent WM_DESTROYCLIPBOARD and the viewer
 *     WM_DRAWCLIPBOARD before the call returns.
 *
 * With the argument "holder" it only puts a text there, with "looker" it
 * writes down each time it can read it or no longer can.
 *
 * Each check is written to stdout as "pm_clipshare_test: <name>: ok" or
 * "...: FAIL got <value> want <value>", followed by
 * "pm_clipshare_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>

/* (Open Watcom's headers leave it out.) */
ULONG APIENTRY WinEnumClipbrdFmts( HAB hab, ULONG fmt );

#define SHARED_NAME "\\SHAREMEM\\WARPINE_CLIPSHARE"
#define FORMAT_NAME "WARPINE_CLIPSHARE"
#define TEXT_LEN    100000L
#define OWN_LEN     10000L
#define PIC_CX      24
#define PIC_CY      10
#define RED         0x00FF0000L
#define BLUE        0x000000FFL

/* The clipboard's data is a ULONG, its memory below 4 GB. */
#define NUMBER_OF( p ) ( (ULONG)(size_t)( p ) )
#define TEXT_AT( n )   ( (const char *)(size_t)( n ) )

#define WM_ASK      ( WM_USER + 1 )     /* to the second: do ASK_* mp1 */
#define WM_NUDGE    ( WM_USER + 2 )     /* to the first, while it waits */
#define ID_LATER    1

enum { ASK_GIVE = 1, ASK_PROMISE, ASK_HOLD, ASK_TEXT, ASK_VIEW, ASK_LEAVE };

typedef struct {
    HWND  second;               /* the second program's client; 0: not up, or gone */
    LONG  rendered;             /* the WM_RENDERFMTs it got */
    LONG  rendered_fmt;         /* the last one's format */
    LONG  rendered_all;         /* its WM_RENDERALLFMTSs */
    LONG  destroyed;            /* its WM_DESTROYCLIPBOARDs */
    LONG  drawn;                /* its WM_DRAWCLIPBOARDs */
    HWND  first;
} SHARED;

static HAB     hab;
static HWND    client;
static SHARED *sh;
static ULONG   own_fmt;
static int     is_second;
static LONG    nudged, drawn_first;
static int     n_checks, n_passed;

static void equal( const char *name, LONG got, LONG want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pm_clipshare_test: %s: ok\n", name );
    } else {
        printf( "pm_clipshare_test: %s: FAIL got %lx want %lx\n", name, (unsigned long)got, (unsigned long)want );
    }
    fflush( stdout );
}

/* The byte at `i` of the program's own format, and the letter of the text. */
static char own_byte( LONG i )  { return (char)( i * 7 + ( i >> 8 ) ); }
static char text_char( LONG i ) { return (char)( 'a' + ( i % 23 ) ); }

/* `len` bytes of giveable shared memory without a name, as the page asks. */
static char *shared( ULONG len )
{
    PVOID p = NULL;
    if( DosAllocSharedMem( &p, NULL, len, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_GIVEABLE ) != NO_ERROR ) return NULL;
    return (char *)p;
}

static BOOL give_text( LONG len )
{
    char *p = shared( len + 1 );
    LONG  i;
    if( p == NULL ) return FALSE;
    for( i = 0; i < len; i++ ) p[i] = text_char( i );
    p[len] = '\0';
    return WinSetClipbrdData( hab, NUMBER_OF( p ), CF_TEXT, CFI_POINTER );
}

static BOOL give_own( void )
{
    char *p = shared( OWN_LEN );
    LONG  i;
    if( p == NULL ) return FALSE;
    for( i = 0; i < OWN_LEN; i++ ) p[i] = own_byte( i );
    return WinSetClipbrdData( hab, NUMBER_OF( p ), own_fmt, CFI_POINTER );
}

/* A memory presentation space with bitmap `hbm`, or a new red one with a
 * blue corner. */
static HPS picture( HDC *hdc, HBITMAP *hbm )
{
    BITMAPINFOHEADER bmih;
    SIZEL  none;
    POINTL p;
    HPS    hps;

    none.cx = none.cy = 0;
    *hdc = DevOpenDC( hab, OD_MEMORY, "*", 0, NULL, NULLHANDLE );
    hps = GpiCreatePS( hab, *hdc, &none, PU_PELS | GPIA_ASSOC | GPIT_MICRO );
    GpiCreateLogColorTable( hps, 0, LCOLF_RGB, 0, 0, NULL );
    if( *hbm != NULLHANDLE ) {
        GpiSetBitmap( hps, *hbm );
        return hps;
    }
    memset( &bmih, 0, sizeof( bmih ) );
    bmih.cbFix = sizeof( bmih );
    bmih.cx = PIC_CX;
    bmih.cy = PIC_CY;
    bmih.cPlanes = 1;
    bmih.cBitCount = 24;
    *hbm = GpiCreateBitmap( hps, (PBITMAPINFOHEADER2)&bmih, 0, NULL, NULL );
    GpiSetBitmap( hps, *hbm );
    p.x = p.y = 0;
    GpiMove( hps, &p );
    GpiSetColor( hps, RED );
    p.x = PIC_CX - 1; p.y = PIC_CY - 1;
    GpiBox( hps, DRO_FILL, &p, 0, 0 );
    GpiSetColor( hps, BLUE );
    GpiSetPel( hps, &p );
    return hps;
}

static void picture_done( HPS hps, HDC hdc )
{
    GpiSetBitmap( hps, NULLHANDLE );
    GpiDestroyPS( hps );
    DevCloseDC( hdc );
}

static BOOL give_picture( void )
{
    HBITMAP hbm = NULLHANDLE;
    HDC     hdc;
    HPS     hps = picture( &hdc, &hbm );
    picture_done( hps, hdc );
    return WinSetClipbrdData( hab, (ULONG)hbm, CF_BITMAP, CFI_HANDLE );
}

/* The length of the clipboard's text, -1 for none or a wrong letter. */
static LONG text_length( void )
{
    const char *p = TEXT_AT( WinQueryClipbrdData( hab, CF_TEXT ) );
    LONG i;
    if( p == NULL ) return -1;
    for( i = 0; p[i] != '\0'; i++ ) if( p[i] != text_char( i ) ) return -1;
    return i;
}

static BOOL own_is_right( void )
{
    const char *p = TEXT_AT( WinQueryClipbrdData( hab, own_fmt ) );
    LONG i;
    if( p == NULL ) return FALSE;
    for( i = 0; i < OWN_LEN; i++ ) if( p[i] != own_byte( i ) ) return FALSE;
    return TRUE;
}

/* ---- the second program ---- */

static void do_ask( HWND hwnd, LONG what )
{
    switch( what ) {
    case ASK_GIVE:
        WinOpenClipbrd( hab );
        WinEmptyClipbrd( hab );
        give_text( TEXT_LEN );
        give_picture();
        give_own();
        WinCloseClipbrd( hab );
        break;
    case ASK_PROMISE:
        WinOpenClipbrd( hab );
        WinEmptyClipbrd( hab );
        WinSetClipbrdData( hab, 0, CF_TEXT, CFI_POINTER );
        WinSetClipbrdData( hab, 0, own_fmt, CFI_POINTER );
        WinSetClipbrdOwner( hab, hwnd );
        WinCloseClipbrd( hab );
        break;
    case ASK_HOLD:
        WinOpenClipbrd( hab );
        WinStartTimer( hab, hwnd, ID_LATER, 500 );
        break;
    case ASK_TEXT:
        WinOpenClipbrd( hab );
        WinEmptyClipbrd( hab );
        give_text( 5 );
        WinCloseClipbrd( hab );
        break;
    case ASK_VIEW:
        WinOpenClipbrd( hab );
        WinSetClipbrdViewer( hab, hwnd );
        WinCloseClipbrd( hab );
        break;
    case ASK_LEAVE:
        WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        break;
    }
}

/* The clipboard's messages to the second program's window. */
static void render( ULONG fmt )
{
    if( fmt == CF_TEXT ) give_text( 9 ); else if( fmt == own_fmt ) give_own();
}

static MRESULT EXPENTRY SecondWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_ASK:
        do_ask( hwnd, LONGFROMMP( mp1 ) );
        return (MRESULT)TRUE;
    case WM_TIMER:
        if( SHORT1FROMMP( mp1 ) != ID_LATER ) break;
        WinStopTimer( hab, hwnd, ID_LATER );
        WinSendMsg( sh->first, WM_NUDGE, 0, 0 );
        WinCloseClipbrd( hab );
        return 0;
    case WM_RENDERFMT:
        sh->rendered++;
        sh->rendered_fmt = LONGFROMMP( mp1 );
        render( LONGFROMMP( mp1 ) );
        return 0;
    case WM_RENDERALLFMTS:
        sh->rendered_all++;
        WinOpenClipbrd( hab );
        render( CF_TEXT );
        render( own_fmt );
        WinCloseClipbrd( hab );
        return 0;
    case WM_DESTROYCLIPBOARD:
        sh->destroyed++;
        return 0;
    case WM_DRAWCLIPBOARD:
        sh->drawn++;
        return 0;
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

/* ---- the first program ---- */

static MRESULT EXPENTRY FirstWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_NUDGE ) { nudged++; return 0; }
    if( msg == WM_DRAWCLIPBOARD ) { drawn_first++; return 0; }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static LONG ask( LONG what ) { return LONGFROMMR( WinSendMsg( sh->second, WM_ASK, MPFROMLONG( what ), 0 ) ); }

/* Wait until the second program's window is there, or gone. */
static BOOL wait_second( BOOL up )
{
    int i;
    for( i = 0; i < 200; i++ ) {
        if( ( sh->second != NULLHANDLE ) == up ) return TRUE;
        DosSleep( 50 );
    }
    return FALSE;
}

static void every_format( void )
{
    ULONG   fmt, flags = 0, all = 0, n = 0, h;
    HBITMAP hbm;
    HDC     hdc;
    HPS     hps;
    POINTL  p;

    equal( "the other program puts three formats there", ask( ASK_GIVE ), TRUE );
    equal( "WinOpenClipbrd", WinOpenClipbrd( hab ), TRUE );
    for( fmt = WinEnumClipbrdFmts( hab, 0 ); fmt != 0; fmt = WinEnumClipbrdFmts( hab, fmt ) ) {
        n++;
        if( fmt == CF_TEXT ) all |= 1;
        if( fmt == CF_BITMAP ) all |= 2;
        if( fmt == own_fmt ) all |= 4;
    }
    equal( "  WinEnumClipbrdFmts: how many", n, 3 );
    equal( "  and which", all, 7 );
    equal( "  WinQueryClipbrdFmtInfo of its own format", WinQueryClipbrdFmtInfo( hab, own_fmt, &flags ), TRUE );
    equal( "  says how it was given", flags, CFI_POINTER );
    equal( "  a text of 100000 characters arrives whole", text_length(), TEXT_LEN );
    equal( "  a format of the program's own too", own_is_right(), TRUE );
    h = WinQueryClipbrdData( hab, own_fmt );
    equal( "  asked for again, it is the same", h != 0 && h == WinQueryClipbrdData( hab, own_fmt ), TRUE );
    hbm = (HBITMAP)WinQueryClipbrdData( hab, CF_BITMAP );
    equal( "  a bitmap is one of this program", hbm != NULLHANDLE, TRUE );
    if( hbm != NULLHANDLE ) {
        hps = picture( &hdc, &hbm );
        p.x = p.y = 0;
        equal( "    its picture", GpiQueryPel( hps, &p ), RED );
        p.x = PIC_CX - 1; p.y = PIC_CY - 1;
        equal( "    to its corner", GpiQueryPel( hps, &p ), BLUE );
        picture_done( hps, hdc );
    }
    equal( "WinCloseClipbrd", WinCloseClipbrd( hab ), TRUE );
    equal( "  when it isn't open", WinCloseClipbrd( hab ), FALSE );
}

static void promises( void )
{
    ask( ASK_PROMISE );
    sh->rendered = 0;
    equal( "the owner is the other program's window", WinQueryClipbrdOwner( hab ) == sh->second, TRUE );
    WinOpenClipbrd( hab );
    equal( "nothing is asked for before it is read", sh->rendered, 0 );
    equal( "a promised format arrives when it is read", own_is_right(), TRUE );
    equal( "  WM_RENDERFMT", sh->rendered, 1 );
    equal( "  names the format", sh->rendered_fmt == (LONG)own_fmt, TRUE );
    own_is_right();
    equal( "  and is sent once", sh->rendered, 1 );
    sh->destroyed = 0;
    equal( "WinEmptyClipbrd", WinEmptyClipbrd( hab ), TRUE );
    equal( "  the owner has had WM_DESTROYCLIPBOARD", sh->destroyed, 1 );
    equal( "  and owns it no more", WinQueryClipbrdOwner( hab ) == NULLHANDLE, TRUE );
    equal( "  nothing is there", WinEnumClipbrdFmts( hab, 0 ), 0 );
    equal( "a promise answers FALSE", WinSetClipbrdData( hab, 0, own_fmt, CFI_POINTER ), FALSE );
    equal( "  without an error", ERRORIDERROR( WinGetLastError( hab ) ), 0 );
    WinCloseClipbrd( hab );
}

static void waiting( void )
{
    ULONG start, end;

    ask( ASK_HOLD );
    nudged = 0;
    DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &start, sizeof( start ) );
    equal( "WinOpenClipbrd while the other has it open", WinOpenClipbrd( hab ), TRUE );
    DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &end, sizeof( end ) );
    equal( "  has waited", end - start >= 200, TRUE );
    equal( "  and run what was sent meanwhile", nudged, 1 );
    WinCloseClipbrd( hab );
}

static void viewers( void )
{
    ask( ASK_VIEW );
    sh->drawn = 0;
    WinOpenClipbrd( hab );
    WinEmptyClipbrd( hab );
    give_text( 5 );
    equal( "the viewer hears nothing while it is open", sh->drawn, 0 );
    WinCloseClipbrd( hab );
    equal( "  and WM_DRAWCLIPBOARD before WinCloseClipbrd returns", sh->drawn, 1 );
    WinOpenClipbrd( hab );
    text_length();
    WinCloseClipbrd( hab );
    equal( "  but nothing of a mere look", sh->drawn, 1 );
    equal( "WinSetClipbrdViewer", WinSetClipbrdViewer( hab, client ), TRUE );
    equal( "  WinQueryClipbrdViewer", WinQueryClipbrdViewer( hab ) == client, TRUE );
    drawn_first = 0;
    ask( ASK_TEXT );
    equal( "  another program's change is told to this one", drawn_first, 1 );
    WinSetClipbrdViewer( hab, NULLHANDLE );
}

static void leaving( void )
{
    ask( ASK_PROMISE );
    sh->rendered_all = 0;
    ask( ASK_LEAVE );
    equal( "the other program ends", wait_second( FALSE ), TRUE );
    equal( "  its window has had WM_RENDERALLFMTS", sh->rendered_all, 1 );
    DosSleep( 300 );
    WinOpenClipbrd( hab );
    equal( "  what it promised is there", text_length(), 9 );
    equal( "  in every format", own_is_right(), TRUE );
    equal( "  and nobody owns it", WinQueryClipbrdOwner( hab ) == NULLHANDLE, TRUE );
    WinEmptyClipbrd( hab );
    WinCloseClipbrd( hab );
}

static APIRET start_second( void )
{
    PTIB        ptib;
    PPIB        ppib;
    char        me[CCHMAXPATH], args[CCHMAXPATH + 16];
    RESULTCODES res;

    DosGetInfoBlocks( &ptib, &ppib );
    if( DosQueryModuleName( ppib->pib_hmte, sizeof( me ), me ) != NO_ERROR ) return 1;
    memset( args, 0, sizeof( args ) );
    strcpy( args, me );
    strcpy( args + strlen( me ) + 1, "second" );
    return DosExecPgm( NULL, 0, EXEC_ASYNC, (PSZ)args, NULL, &res, (PSZ)me );
}

/* The command line's first argument. */
static const char *argument( void )
{
    PTIB ptib;
    PPIB ppib;
    DosGetInfoBlocks( &ptib, &ppib );
    return ppib->pib_pchcmd == NULL ? "" : ppib->pib_pchcmd + strlen( ppib->pib_pchcmd ) + 1;
}

/* ---- "holder" and "looker": what a package that is not active gets ---- */

static MRESULT EXPENTRY LookerWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    static int last = -1;
    int        reads;

    if( msg != WM_TIMER ) return WinDefWindowProc( hwnd, msg, mp1, mp2 );
    reads = WinQueryClipbrdData( hab, CF_TEXT ) != 0;
    if( WinOpenClipbrd( hab ) ) {
        reads |= WinQueryClipbrdData( hab, CF_TEXT ) != 0 ? 2 : 0;
        WinCloseClipbrd( hab );
    }
    if( reads != last ) printf( "pm_clipshare_test: looker %s\n", reads == 0 ? "has nothing" : reads == 3 ? "reads" : "is half refused" );
    fflush( stdout );
    last = reads;
    return 0;
}

/* The clipboard's text is there for a window at `x`, or looked for by it. */
static int alone( BOOL looks )
{
    HMQ   hmq;
    HWND  frame;
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, (PSZ)"ClipAlone", looks ? LookerWndProc : WinDefWindowProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, (PSZ)"ClipAlone", (PSZ)( looks ? "looker" : "holder" ), 0, NULLHANDLE, 0, &client );
    WinSetWindowPos( frame, HWND_TOP, looks ? 400 : 40, 400, 300, 120, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    if( looks ) {
        WinStartTimer( hab, client, ID_LATER, 100 );
    } else {
        WinOpenClipbrd( hab );
        WinEmptyClipbrd( hab );
        give_text( 5 );
        WinCloseClipbrd( hab );
        printf( "pm_clipshare_test: holder ready\n" );
        fflush( stdout );
    }
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}

int main( void )
{
    HMQ   hmq;
    HWND  frame;
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR;
    PVOID mem;

    if( strcmp( argument(), "holder" ) == 0 || strcmp( argument(), "looker" ) == 0 )
        return alone( argument()[0] == 'l' );
    is_second = strcmp( argument(), "second" ) == 0;
    if( is_second ) {
        if( DosGetNamedSharedMem( &mem, (PSZ)SHARED_NAME, PAG_READ | PAG_WRITE ) != NO_ERROR ) return 2;
    } else {
        if( DosAllocSharedMem( &mem, (PSZ)SHARED_NAME, sizeof( SHARED ), PAG_COMMIT | PAG_READ | PAG_WRITE ) != NO_ERROR ) return 2;
        memset( mem, 0, sizeof( SHARED ) );
    }
    sh = (SHARED *)mem;

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    own_fmt = WinAddAtom( WinQuerySystemAtomTable(), (PSZ)FORMAT_NAME );
    WinRegisterClass( hab, (PSZ)"ClipShare", is_second ? SecondWndProc : FirstWndProc, 0, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &flags, (PSZ)"ClipShare", (PSZ)"Clipboard", 0, NULLHANDLE, 0, &client );
    WinSetWindowPos( frame, HWND_TOP, is_second ? 400 : 40, 400, 300, 120, SWP_MOVE | SWP_SIZE | SWP_SHOW );

    if( is_second ) {
        sh->second = client;
        while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
        WinDestroyWindow( frame );
        sh->second = NULLHANDLE;
    } else {
        sh->first = client;
        if( start_second() != NO_ERROR || !wait_second( TRUE ) ) {
            equal( "the second program starts", FALSE, TRUE );
        } else {
            every_format();
            promises();
            waiting();
            viewers();
            leaving();
        }
        printf( "pm_clipshare_test: done %d/%d\n", n_passed, n_checks );
        fflush( stdout );
        WinDestroyWindow( frame );
    }
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
