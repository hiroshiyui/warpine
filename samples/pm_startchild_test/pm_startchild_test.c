/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_startchild_test.c - WinStartApp's pszIcon and SAF_STARTCHILDAPP
 * (Warpine, round seven P6)
 *
 * The program runs itself again in four modes, told apart by the first
 * word of the command line read from pib_pchcmd (the C runtime's argv is
 * not used):
 *   - (none): the checks. It writes a small icon file, STARTCH.ICO, and
 *     starts "frame" in the folder STCHDIR with it as PROGDETAILS.pszIcon
 *     (a name relative to the starter's directory): that copy's first
 *     frame answers WM_QUERYICON with an icon, and ends with code 21 (20
 *     without one). Then it makes two named pipes and starts "host", which
 *     starts "linger 1" with SAF_STARTCHILDAPP and "linger 2" without it,
 *     waits until both have opened their pipes, and ends. "linger 1" ends
 *     with it, so its pipe breaks within a few seconds; "linger 2" runs on,
 *     its pipe still connected, until this copy closes it.
 *   - "frame": the first frame and its icon, as above.
 *   - "host": starts the two lingering copies and ends.
 *   - "linger N": opens \PIPE\STARTCH\N and reads it until it is closed;
 *     "linger 3" first starts "linger 4" with SAF_STARTCHILDAPP, and those
 *     two sleep once they have opened their pipes, ended only from outside.
 *   - "killhost" (round eight R7; run by the integration test, which kills
 *     it): makes pipes 3 and 4, starts "linger 3" with SAF_STARTCHILDAPP,
 *     waits until both copies have opened them, prints
 *     "pm_startchild_test: killhost ready" and sleeps. Killed from outside,
 *     it never reaches its normal end, and both copies must end anyway.
 * Each check prints
 *   pm_startchild_test: <name>: ok
 *   pm_startchild_test: <name>: FAIL got <value> want <value>
 * followed by "pm_startchild_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_DOS
#define INCL_DOSNMPIPES
#define INCL_DOSERRORS
#include <os2.h>
#include <string.h>

#define PREFIX     "pm_startchild_test: "
#define FRAME_RC   21
#define NO_ICON_RC 20
#define START_ICON  "STARTCH.ICO"
#define START_DIR   "STCHDIR"  /* the started copy's own folder */
#define PIPE_1     "\\PIPE\\STARTCH\\1"
#define PIPE_2     "\\PIPE\\STARTCH\\2"
#define PIPE_3     "\\PIPE\\STARTCH\\3"
#define PIPE_4     "\\PIPE\\STARTCH\\4"
/* How long the first lingering copy may outlive its starter, in ms. */
#define END_WAIT   8000

static int  n_checks = 0;
static int  n_passed = 0;
static char exe_path[CCHMAXPATH];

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
    char  line[200], *p;
    p = append_str( line, PREFIX );
    p = append_str( p, what );
    if( got == want ) {
        append_str( p, ": ok\r\n" );
        n_passed++;
    } else {
        p = append_str( p, ": FAIL got " );
        p = append_long( p, got );
        p = append_str( p, " want " );
        p = append_long( p, want );
        append_str( p, "\r\n" );
    }
    write_stdout( line );
    n_checks++;
}

/* The arguments after the program name in the command line. */
static const char *command_args( void )
{
    PTIB ptib;
    PPIB ppib;
    DosGetInfoBlocks( &ptib, &ppib );
    if( ppib->pib_pchcmd == NULL ) return "";
    return ppib->pib_pchcmd + strlen( ppib->pib_pchcmd ) + 1;
}

static int starts_with_word( const char *args, const char *w )
{
    size_t n = strlen( w );
    while( *args == ' ' ) args++;
    return strncmp( args, w, n ) == 0 && ( args[n] == ' ' || args[n] == '\0' );
}

/* Start this program again with `params` and `options`, its end told to
 * `notify` (NULLHANDLE: nobody). */
static HAPP start_self( HWND notify, const char *params, ULONG options )
{
    PROGDETAILS pd;
    memset( &pd, 0, sizeof( pd ) );
    pd.Length = sizeof( pd );
    pd.progt.progc = PROG_DEFAULT;
    pd.progt.fbVisible = SHE_VISIBLE;
    pd.pszExecutable = exe_path;
    return WinStartApp( notify, &pd, (PSZ)params, NULL, options | SAF_BACKGROUND );
}

/* ---------- the copies ---------- */

static int frame_main( void )
{
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    ULONG fl = FCF_TITLEBAR | FCF_SHELLPOSITION | FCF_SYSMENU;
    HWND  client, frame;
    int   rc;
    WinRegisterClass( hab, "StartChild", WinDefWindowProc, 0, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, "StartChild", "Icon", 0, NULLHANDLE, 1, &client );
    rc = (HPOINTER)WinSendMsg( frame, WM_QUERYICON, 0, 0 ) != NULLHANDLE ? FRAME_RC : NO_ICON_RC;
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return rc;
}

static int host_main( void )
{
    HAB hab = WinInitialize( 0 );
    if( start_self( NULLHANDLE, "linger 1", SAF_STARTCHILDAPP ) == NULLHANDLE ) return 2;
    if( start_self( NULLHANDLE, "linger 2", 0 ) == NULLHANDLE ) return 3;
    /* Both are told by their starter's pipes once they opened them; this
     * copy only gives them time to. */
    DosSleep( 3000 );
    WinTerminate( hab );
    return 0;
}

static int linger_main( const char *pipe )
{
    HFILE h;
    ULONG action, got;
    char  c;
    int   i;
    if( pipe == PIPE_3 ) {
        HAB hab = WinInitialize( 0 );
        (void)hab;
        if( start_self( NULLHANDLE, "linger 4", SAF_STARTCHILDAPP ) == NULLHANDLE ) return 5;
    }
    for( i = 0; i < 100; i++ ) {
        if( DosOpen( (PSZ)pipe, &h, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
                     OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL ) == NO_ERROR ) break;
        DosSleep( 100 );
    }
    if( i == 100 ) return 4;
    /* The killed starter's copies must not end by their pipes breaking:
     * they sleep, so only the end of their starter can end them. */
    if( pipe == PIPE_3 || pipe == PIPE_4 ) for( ;; ) DosSleep( 1000 );
    /* Read until the starter closes its end (it never writes). */
    while( DosRead( h, &c, 1, &got ) == NO_ERROR && got > 0 ) ;
    DosClose( h );
    return 0;
}

/* Two pipes, a child application that starts one of its own, and a wait
 * to be killed. */
static int killhost_main( void )
{
    HAB   hab = WinInitialize( 0 );
    HPIPE p[2];
    int   k;
    for( k = 0; k < 2; k++ ) {
        if( DosCreateNPipe( (PSZ)( k ? PIPE_4 : PIPE_3 ), &p[k], NP_ACCESS_DUPLEX,
                            NP_WAIT | NP_TYPE_BYTE | NP_READMODE_BYTE | 1, 64, 64, 0 ) != NO_ERROR ) return 6;
    }
    if( start_self( NULLHANDLE, "linger 3", SAF_STARTCHILDAPP ) == NULLHANDLE ) return 7;
    for( k = 0; k < 2; k++ ) if( DosConnectNPipe( p[k] ) != NO_ERROR ) return 8;
    DosWrite( 1, PREFIX "killhost ready\r\n", sizeof( PREFIX "killhost ready\r\n" ) - 1, (PULONG)&k );
    for( ;; ) DosSleep( 1000 );
    WinTerminate( hab );
    return 0;
}

/* ---------- the checks ---------- */

/* A 32 x 32 monochrome icon file (BFT_ICON): the AND and XOR masks one
 * above the other, all clear but a solid square. */
static void write_icon( void )
{
    static UCHAR icon[14 + 12 + 6 + 4 * 64];
    HFILE h;
    ULONG action, written;
    int   row;
    memset( icon, 0, sizeof( icon ) );
    icon[0] = 'I'; icon[1] = 'C';
    *(ULONG *)( icon + 2 ) = sizeof( icon );
    *(ULONG *)( icon + 10 ) = 14 + 12 + 6;         /* offBits */
    *(ULONG *)( icon + 14 ) = 12;                  /* cbFix */
    *(USHORT *)( icon + 18 ) = 32;                 /* cx */
    *(USHORT *)( icon + 20 ) = 64;                 /* cy: both masks */
    *(USHORT *)( icon + 22 ) = 1;                  /* planes */
    *(USHORT *)( icon + 24 ) = 1;                  /* bits a pel */
    icon[29] = icon[30] = icon[31] = 0xFF;         /* colour 1: white */
    /* The XOR mask (rows 0-31) clear, the AND mask (rows 32-63) set
     * (transparent) but for a square in the middle. */
    for( row = 32; row < 64; row++ ) {
        UCHAR *r = icon + 32 + 4 * row;
        memset( r, 0xFF, 4 );
        if( row >= 40 && row < 56 ) r[1] = r[2] = 0;
    }
    if( DosOpen( START_ICON, &h, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                 OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL ) != NO_ERROR ) return;
    DosWrite( h, icon, sizeof( icon ), &written );
    DosClose( h );
}

/* Wait for application `happ` to end: its return code (-1 on a timeout). */
static LONG wait_app( HAB hab, HWND notify, HAPP happ )
{
    QMSG qmsg;
    int  i;
    for( i = 0; i < 200; i++ ) {
        while( WinPeekMsg( hab, &qmsg, notify, WM_APPTERMINATENOTIFY, WM_APPTERMINATENOTIFY, PM_REMOVE ) )
            if( (HAPP)qmsg.mp1 == happ ) return LONGFROMMP( qmsg.mp2 );
        DosSleep( 50 );
    }
    return -1;
}

static HPIPE make_pipe( const char *name )
{
    HPIPE p = NULLHANDLE;
    if( DosCreateNPipe( (PSZ)name, &p, NP_ACCESS_DUPLEX, NP_NOWAIT | NP_TYPE_BYTE | NP_READMODE_BYTE | 1,
                        64, 64, 0 ) != NO_ERROR ) return NULLHANDLE;
    return p;
}

/* Wait until a client opened pipe `p`: whether it did within `ms`. */
static BOOL wait_connected( HPIPE p, ULONG ms )
{
    ULONG t;
    for( t = 0; t < ms; t += 100 ) {
        APIRET rc = DosConnectNPipe( p );
        if( rc == NO_ERROR ) return TRUE;
        DosSleep( 100 );
    }
    return FALSE;
}

/* Whether the client of pipe `p` closed its end within `ms`: the pipe's
 * state is then NP_STATE_CLOSING (Control Program Reference, DosPeekNPipe). */
static BOOL wait_closed( HPIPE p, ULONG ms )
{
    ULONG       t, got, state;
    char        c;
    AVAILDATA   avail;
    for( t = 0; t < ms; t += 100 ) {
        APIRET rc = DosPeekNPipe( p, &c, 0, &got, &avail, &state );
        if( rc == ERROR_BROKEN_PIPE || ( rc == NO_ERROR && state == NP_STATE_CLOSING ) ) return TRUE;
        DosSleep( 100 );
    }
    return FALSE;
}

int main( void )
{
    PTIB  ptib;
    PPIB  ppib;
    const char *args = command_args();
    HAB   hab;
    HMQ   hmq;
    HWND  notify;
    HAPP  happ;
    HPIPE p1, p2;
    char  line[64];

    DosGetInfoBlocks( &ptib, &ppib );
    DosQueryModuleName( ppib->pib_hmte, sizeof( exe_path ), exe_path );
    if( starts_with_word( args, "frame" ) ) return frame_main();
    if( starts_with_word( args, "host" ) ) return host_main();
    if( starts_with_word( args, "killhost" ) ) return killhost_main();
    if( starts_with_word( args, "linger" ) ) {
        while( *args == ' ' ) args++;
        return linger_main( args[7] == '1' ? PIPE_1 : args[7] == '2' ? PIPE_2 : args[7] == '3' ? PIPE_3 : PIPE_4 );
    }

    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WinRegisterClass( hab, "StartChildMain", WinDefWindowProc, 0, 0 );
    notify = WinCreateWindow( HWND_OBJECT, "StartChildMain", "", 0, 0, 0, 0, 0, NULLHANDLE, HWND_TOP, 1, NULL, NULL );

    write_icon();
    happ = WinStartApp( notify, NULL, NULL, NULL, 0 );
    check( "WinStartApp refuses no PROGDETAILS", happ == NULLHANDLE, TRUE );
    {
        PROGDETAILS pd;
        char        dir[CCHMAXPATH];
        /* Started in another folder: the relative icon name is the
         * starter's, qualified by its current directory. */
        DosCreateDir( START_DIR, NULL );
        if( DosQueryPathInfo( START_DIR, FIL_QUERYFULLNAME, dir, sizeof( dir ) ) != NO_ERROR ) dir[0] = '\0';
        memset( &pd, 0, sizeof( pd ) );
        pd.Length = sizeof( pd );
        pd.progt.progc = PROG_DEFAULT;
        pd.pszExecutable = exe_path;
        pd.pszIcon = START_ICON;
        pd.pszStartupDir = dir;
        happ = WinStartApp( notify, &pd, "frame", NULL, SAF_BACKGROUND );
    }
    check( "WinStartApp with pszIcon", happ != NULLHANDLE, TRUE );
    check( "... the first frame took the icon", wait_app( hab, notify, happ ), FRAME_RC );

    p1 = make_pipe( PIPE_1 );
    p2 = make_pipe( PIPE_2 );
    check( "the two pipes", p1 != NULLHANDLE && p2 != NULLHANDLE, TRUE );
    happ = start_self( notify, "host", 0 );
    check( "WinStartApp starts the host", happ != NULLHANDLE, TRUE );
    check( "both lingering copies opened their pipes",
           wait_connected( p1, 10000 ) && wait_connected( p2, 10000 ), TRUE );
    check( "the host ended", wait_app( hab, notify, happ ), 0 );
    check( "SAF_STARTCHILDAPP: the first ended with its starter", wait_closed( p1, END_WAIT ), TRUE );
    check( "without it: the second runs on", wait_closed( p2, 500 ), FALSE );
    /* Let the second go. */
    DosClose( p2 );
    DosClose( p1 );
    DosDelete( START_ICON );

    append_str( append_long( append_str( append_long( append_str( line, PREFIX "done " ),
                n_passed ), "/" ), n_checks ), "\r\n" );
    write_stdout( line );
    WinDestroyWindow( notify );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return 0;
}
