/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_boxes_test.c - what message boxes and the standard dialogs tell the
 * program (ADR-0249, round 7c):
 *
 *   - WinMessageBox without a title is titled "Error"; its idWindow is what
 *     an HK_HELP hook hears when Help is pressed; WM_CLOSE is MBID_CANCEL;
 *   - WinMessageBox2: the first button with BS_DEFAULT is the default; a
 *     non-modal box that is dismissed gives its owner the activation back;
 *   - a modeless font or file dialog that is dismissed sends its owner
 *     WM_COMMAND with the dialog's identity (CMDSRC_FONTDLG, CMDSRC_FILEDLG);
 *   - a font dialog's procedure limits what the user picks by changing the
 *     string it is told of (FNTM_POINTSIZECHANGED, FNTM_FACENAMECHANGED);
 *   - Help in a standard dialog reaches the hook, too.
 *
 * It works the boxes itself, by timers and messages. Each check is written
 * to stdout as "pm_boxes_test: <name>: ok" or "...: FAIL got <value> want
 * <value>", followed by "pm_boxes_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#define INCL_GPI
#define INCL_ERRORS
#define INCL_WINSTDFILE
#define INCL_WINSTDFONT
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define ID_BOX    77
#define TIMER_GO  1

static HAB    hab;
static HWND   frame, client, box;
static int    n_checks, n_passed;

static int    step, helps, dismissed, told_id, told_source;
static LONG   help_topic, sizes_told, names_told;
static CHAR   title[40];
static FONTDLG font;
static FILEDLG file;
static CHAR   family[FACESIZE], mono[FACESIZE];

static void equal( const char *name, LONG got, LONG want )
{
    n_checks++;
    if( got == want ) {
        n_passed++;
        printf( "pm_boxes_test: %s: ok\n", name );
    } else {
        printf( "pm_boxes_test: %s: FAIL got %ld want %ld\n", name, (long)got, (long)want );
    }
    fflush( stdout );
}

/* HK_HELP: takes every request. */
BOOL EXPENTRY help_hook( HAB h, LONG mode, ULONG topic, ULONG sub, PRECTL position )
{
    (void)h; (void)mode; (void)sub; (void)position;
    helps++;
    help_topic = (LONG)topic;
    return( TRUE );
}

/* The dialog on the screen: the desktop's topmost window. */
static HWND top( void )
{
    return( WinQueryActiveWindow( HWND_DESKTOP ) );
}

/* No size over 14 points, and never the serif family. */
MRESULT EXPENTRY font_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    PSZ text = (PSZ)PVOIDFROMMP( mp1 );

    if( msg == FNTM_POINTSIZECHANGED ) {
        sizes_told++;
        if( LONGFROMMP( mp2 ) > MAKEFIXED( 14, 0 ) ) strcpy( (char *)text, "14" );
        return( 0 );
    }
    if( msg == FNTM_FACENAMECHANGED ) {
        names_told++;
        if( strstr( (char *)text, "Serif" ) != NULL ) strcpy( (char *)text, mono );
        return( 0 );
    }
    return( WinDefFontDlgProc( hwnd, msg, mp1, mp2 ) );
}

static void open_font( void )
{
    memset( &font, 0, sizeof( font ) );
    font.cbSize = sizeof( font );
    font.hpsScreen = NULLHANDLE;
    font.fl = FNTS_MODELESS | FNTS_HELPBUTTON;
    font.pszFamilyname = (PSZ)family;
    font.usFamilyBufLen = sizeof( family );
    font.fxPointSize = MAKEFIXED( 10, 0 );
    font.clrFore = CLR_BLACK;
    font.clrBack = CLR_WHITE;
    font.pfnDlgProc = (PFNWP)font_proc;
    box = WinFontDlg( HWND_DESKTOP, frame, &font );
    equal( "a modeless font dialog", WinIsWindow( hab, box ), TRUE );
}

static void open_file( void )
{
    memset( &file, 0, sizeof( file ) );
    file.cbSize = sizeof( file );
    file.fl = FDS_OPEN_DIALOG | FDS_MODELESS | FDS_HELPBUTTON;
    box = WinFileDlg( HWND_DESKTOP, frame, &file );
    equal( "a modeless file dialog", WinIsWindow( hab, box ), TRUE );
}

static void open_box2( ULONG style, ULONG first )
{
    static union { MB2INFO info; CHAR room[sizeof( MB2INFO ) + 2 * sizeof( MB2D )]; } u;

    memset( &u, 0, sizeof( u ) );
    u.info.cb = sizeof( MB2INFO ) + sizeof( MB2D );
    u.info.cButtons = 2;
    u.info.flStyle = style;
    u.info.hwndNotify = client;
    strcpy( (char *)u.info.mb2d[0].achText, "One" );
    u.info.mb2d[0].idButton = 11;
    u.info.mb2d[0].flStyle = first;
    strcpy( (char *)u.info.mb2d[1].achText, "Two" );
    u.info.mb2d[1].idButton = 12;
    u.info.mb2d[1].flStyle = BS_DEFAULT;
    box = (HWND)WinMessageBox2( HWND_DESKTOP, frame, (PSZ)"Which one?", (PSZ)"Two buttons", 5, &u.info );
}

/* While a box runs, the timer goes on: each step works what is open. */
static void next( void )
{
    HWND  field;
    SHORT i;
    ULONG answer;

    switch( ++step ) {
    case 1:
        /* (Its answer comes when steps 2 and 3 have worked it.) */
        answer = WinMessageBox( HWND_DESKTOP, frame, (PSZ)"No title", NULL, ID_BOX, MB_OK | MB_HELP | MB_MOVEABLE );
        equal( "closed: MBID_CANCEL", (LONG)answer, MBID_CANCEL );
        break;
    case 2:
        WinQueryWindowText( top(), sizeof( title ), (PSZ)title );
        equal( "no title is \"Error\"", strcmp( title, "Error" ), 0 );
        equal( "idWindow is its identity", WinQueryWindowUShort( top(), QWS_ID ), ID_BOX );
        WinPostMsg( WinWindowFromID( top(), MBID_HELP ), BM_CLICK, MPFROMSHORT( TRUE ), 0 );
        break;
    case 3:
        equal( "Help: the hook was called", helps, 1 );
        equal( "with idWindow", help_topic, ID_BOX );
        WinPostMsg( top(), WM_CLOSE, 0, 0 );
        break;
    case 4:
        open_box2( MB_NONMODAL | MB_MOVEABLE, BS_DEFAULT );
        equal( "a non-modal box is active", top() == box, TRUE );
        equal( "the first default button is it", WinQueryFocus( HWND_DESKTOP ) == WinWindowFromID( box, 11 ), TRUE );
        WinPostMsg( WinWindowFromID( box, 12 ), BM_CLICK, MPFROMSHORT( TRUE ), 0 );
        break;
    case 5:
        equal( "WM_MSGBOXDISMISS told the button", dismissed, 12 );
        equal( "the box is not seen", WinIsWindowVisible( box ), FALSE );
        equal( "nor active", top() == frame, TRUE );
        equal( "and has no focus", WinIsChild( WinQueryFocus( HWND_DESKTOP ), box ), FALSE );
        WinDestroyWindow( box );
        open_font();
        break;
    case 6:
        field = WinWindowFromID( box, DID_SIZE );
        sizes_told = 0;
        WinSetWindowText( field, (PSZ)"40" );
        break;
    case 7:
        equal( "a size was told", sizes_told > 0, TRUE );
        WinQueryWindowText( WinWindowFromID( box, DID_SIZE ), sizeof( title ), (PSZ)title );
        equal( "the procedure's limit is shown", strcmp( title, "14" ), 0 );
        /* The first family is the monospaced one; then the serif one. */
        field = WinWindowFromID( box, DID_NAME );
        WinSendMsg( field, LM_QUERYITEMTEXT, MPFROM2SHORT( 0, sizeof( mono ) ), MPFROMP( mono ) );
        names_told = 0;
        for( i = 0; i < SHORT1FROMMR( WinSendMsg( field, LM_QUERYITEMCOUNT, 0, 0 ) ); i++ ) {
            WinSendMsg( field, LM_QUERYITEMTEXT, MPFROM2SHORT( i, sizeof( title ) ), MPFROMP( title ) );
            if( strstr( title, "Serif" ) != NULL ) break;
        }
        WinSendMsg( field, LM_SELECTITEM, MPFROMSHORT( i ), MPFROMSHORT( TRUE ) );
        break;
    case 8:
        equal( "a family was told", names_told > 0, TRUE );
        WinQueryWindowText( WinWindowFromID( box, DID_NAME ), sizeof( title ), (PSZ)title );
        equal( "the procedure's other one is shown", strcmp( title, mono ), 0 );
        helps = 0;
        WinPostMsg( WinWindowFromID( box, DID_HELP_BUTTON ), BM_CLICK, MPFROMSHORT( TRUE ), 0 );
        break;
    case 9:
        equal( "Help in the font dialog: the hook", helps, 1 );
        WinPostMsg( box, WM_COMMAND, MPFROMSHORT( DID_OK ), MPFROM2SHORT( CMDSRC_PUSHBUTTON, FALSE ) );
        break;
    case 10:
        equal( "OK: the size as limited", (LONG)font.fxPointSize, MAKEFIXED( 14, 0 ) );
        equal( "lReturn", font.lReturn, DID_OK );
        equal( "its owner was told: the identity", told_id, DID_FONT_DIALOG );
        equal( "and CMDSRC_FONTDLG", told_source, CMDSRC_FONTDLG );
        WinDestroyWindow( box );
        open_file();
        break;
    case 11:
        helps = 0;
        WinPostMsg( WinWindowFromID( box, DID_HELP_PB ), BM_CLICK, MPFROMSHORT( TRUE ), 0 );
        break;
    case 12:
        equal( "Help in the file dialog: the hook", helps, 1 );
        WinPostMsg( box, WM_COMMAND, MPFROMSHORT( DID_CANCEL ), MPFROM2SHORT( CMDSRC_PUSHBUTTON, FALSE ) );
        break;
    case 13:
        equal( "Cancel: lReturn", file.lReturn, DID_CANCEL );
        equal( "the owner was told: the file dialog", told_id, DID_FILE_DIALOG );
        equal( "and CMDSRC_FILEDLG", told_source, CMDSRC_FILEDLG );
        WinDestroyWindow( box );
        WinStopTimer( hab, client, TIMER_GO );
        WinPostMsg( client, WM_QUIT, 0, 0 );
        break;
    }
}

MRESULT EXPENTRY client_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    HPS   hps;
    RECTL rcl;

    switch( msg ) {
    case WM_PAINT:
        hps = WinBeginPaint( hwnd, NULLHANDLE, &rcl );
        WinFillRect( hps, &rcl, SYSCLR_WINDOW );
        WinEndPaint( hps );
        return( 0 );
    case WM_TIMER:
        next();
        return( 0 );
    case WM_COMMAND:
        told_id = SHORT1FROMMP( mp1 );
        told_source = SHORT1FROMMP( mp2 );
        return( 0 );
    case WM_MSGBOXDISMISS:
        dismissed = (int)LONGFROMMP( mp2 );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

int main( void )
{
    static CHAR cls[] = "BoxesClient";
    HMQ   hmq;
    QMSG  qmsg;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_TASKLIST | FCF_SHELLPOSITION;

    hab = WinInitialize( 0 );
    equal( "a box without a message queue", (LONG)WinMessageBox( HWND_DESKTOP, HWND_DESKTOP, (PSZ)"x", (PSZ)"y", 0, MB_OK ), MBID_ERROR );
    equal( "is PMERR_NO_MSG_QUEUE", (LONG)ERRORIDERROR( WinGetLastError( hab ) ), PMERR_NO_MSG_QUEUE );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, (PSZ)cls, (PFNWP)client_proc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, WS_VISIBLE, &flags, (PSZ)cls, (PSZ)"Boxes", 0, NULLHANDLE, 1, &client );
    WinSetHook( hab, hmq, HK_HELP, (PFN)help_hook, NULLHANDLE );
    WinStartTimer( hab, client, TIMER_GO, 250 );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    equal( "every step ran", step, 13 );
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    printf( "pm_boxes_test: done %d/%d\n", n_passed, n_checks );
    return( n_passed == n_checks ? 0 : 1 );
}
