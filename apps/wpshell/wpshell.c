/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpshell.c - WPSHELL.EXE, the Workplace Shell process (ADR-0162).
 *
 * It holds the session's Workplace objects: it serves the pipe
 * \PIPE\WARPINE\WPS, and every other program's WinCreateObject,
 * WinSetObjectData, WinDestroyObject, WinOpenObject, WinMoveObject,
 * WinCopyObject and WinCreateShadow come to it there.
 * Creating the pipe is the claim on the session: a second shell finds it
 * taken and ends. In this process the host carries those calls out itself
 * (the profile records of ADR-0130); the shell then makes, updates, frees,
 * opens, moves, copies or shadows the object with libwps, here linked as WPSCLS.DLL, so class DLLs
 * share its WPObject.
 *
 * The pipe's thread posts each request to the main thread's object window
 * and waits for its answer, so the objects and their views live on the
 * thread that reads the shell's messages.
 *
 * At its start it gives every installed application (C:\WARPINE\APPS) a
 * program object in the Productivity folder: a directory <NAME> with
 * <NAME>.EXE (ADR-0150), or a package NAME.WAP dropped there (ADR-0165).
 *
 *   WPSHELL          serve the session's objects until asked to stop
 *   WPSHELL /Q       ask the running shell to stop
 *
 * Requests (Warpine's own format, as src/loader/pmwp_objects.rs writes
 * them): the operation, two numbers, then four strings, each a 16-bit
 * length and its bytes; the answer is one 32-bit number.
 */
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wpdesk.h>
#include <wppgm.h>
#include <wpshadow.h>
#include <wptrans.h>

#define WPS_PIPE      "\\PIPE\\WARPINE\\WPS"
#define PIPE_BUFFER   32768
#define MAX_STRING    4096
#define OP_CREATE     1
#define OP_SET_DATA   2
#define OP_DESTROY    3
#define OP_OPEN       4
#define OP_QUIT       5
#define OP_MOVE       6
#define OP_COPY       7
#define OP_SHADOW     8
#define OPEN_CONCURRENT 0x80000000UL
#define WM_WPS_REQUEST  ( WM_USER + 1 )
#define SHELL_CLASS     "WrpWorkplaceShell"

/* A request taken apart: its strings NUL-terminated copies. */
typedef struct {
    ULONG op, a, b;
    char  s[4][MAX_STRING + 1];
} REQUEST;

static HWND  hwnd_shell;
static HPIPE pipe;
static HEV   done;
static ULONG answer_of;
/* The request the pipe's thread hands to the main thread, and whether one
 * waits: WM_WPS_REQUEST's own parameters are never read, so a message
 * another program posts to this window carries out nothing of its own
 * (code review 2026-12-06). */
static REQUEST        pending;
static volatile ULONG has_pending;

/* The request in `msg` (`len` bytes) into `r`; FALSE when it is malformed. */
static BOOL parse( const unsigned char *msg, ULONG len, REQUEST *r )
{
    ULONG at = 12, i;
    if( len < 12 ) return( FALSE );
    memcpy( &r->op, msg, 4 );
    memcpy( &r->a, msg + 4, 4 );
    memcpy( &r->b, msg + 8, 4 );
    for( i = 0; i < 4; i++ ) {
        USHORT n;
        if( at + 2 > len ) return( FALSE );
        memcpy( &n, msg + at, 2 );
        at += 2;
        if( n > MAX_STRING || at + n > len ) return( FALSE );
        memcpy( r->s[i], msg + at, n );
        r->s[i][n] = '\0';
        at += n;
    }
    return( at == len );
}

/* The object of handle `h`, made or awakened (locked by wpclsQueryObject). */
static WPObject *object( HOBJECT h )
{
    return( h ? _wpclsQueryObject( _WPObject, h ) : 0 );
}

/* The folder of handle `h`, made or awakened and locked; 0 for none or an
 * object that is no folder. */
static WPFolder *folder( HOBJECT h )
{
    WPObject *obj = object( h );
    if( obj && !_somIsA( obj, _WPFolder ) ) { _wpUnlockObject( obj ); obj = 0; }
    return( (WPFolder *)obj );
}

/* Move, copy or shadow the object of handle `h` into the folder of handle
 * `dest` (WinMoveObject / WinCopyObject / WinCreateShadow): the handle of
 * the object moved (it may change: a file's handle follows its path), of
 * the copy or of the shadow; 0 when it cannot be done. */
static HOBJECT place( ULONG op, HOBJECT h, HOBJECT dest )
{
    WPObject *obj = object( h ), *made = 0;
    WPFolder *to = folder( dest );
    HOBJECT   answer = 0;
    if( obj && to ) {
        switch( op ) {
        case OP_MOVE:
            if( _wpMoveObject( obj, to ) ) answer = _wpQueryHandle( obj );
            break;
        case OP_COPY:
            made = _wpCopyObject( obj, to, FALSE );
            break;
        case OP_SHADOW:
            made = _wpCreateShadowObject( obj, to, FALSE );
            break;
        }
        if( made ) answer = _wpQueryHandle( made );
    }
    if( to ) _wpUnlockObject( to );
    if( obj ) _wpUnlockObject( obj );
    return( answer );
}

/* Carry out request `r` with libwps; its answer. */
static ULONG carry_out( REQUEST *r )
{
    WPObject *obj;
    ULONG     ok = 0;
    switch( r->op ) {
    case OP_CREATE: {
        /* The host here records it (ADR-0130); made now, here. */
        HOBJECT h = WinCreateObject( r->s[0], r->s[1], r->s[2], r->s[3], r->a );
        if( h && ( obj = object( h ) ) ) _wpUnlockObject( obj );
        return( h );
    }
    case OP_SET_DATA:
        /* Queued by the host, applied to the awake object at once. */
        if( ( ok = WinSetObjectData( r->a, r->s[0] ) ) && ( obj = object( r->a ) ) ) _wpUnlockObject( obj );
        return( ok );
    case OP_DESTROY:
        /* A class this process cannot load leaves only its record. */
        if( !( obj = object( r->a ) ) ) return( WinDestroyObject( r->a ) );
        _wpUnlockObject( obj );
        return( _wpFree( obj ) );
    case OP_OPEN:
        if( !( obj = object( r->a ) ) ) return( 0 );
        ok = ( r->b & OPEN_CONCURRENT ? _wpViewObject( obj, NULLHANDLE, r->b & ~OPEN_CONCURRENT, 0 )
                                      : _wpOpen( obj, NULLHANDLE, r->b & ~OPEN_CONCURRENT, 0 ) ) != NULLHANDLE;
        _wpUnlockObject( obj );
        return( ok );
    case OP_MOVE:
    case OP_COPY:
    case OP_SHADOW:
        return( place( r->op, r->a, r->b ) );
    }
    return( 0 );
}

/* One line per request: what it was, its answer and the object's title. */
static void report( const REQUEST *r, ULONG answer )
{
    static const char *const names[] = { "?", "create", "set", "destroy", "open", "?", "move", "copy", "shadow" };
    HOBJECT   h = r->op == OP_CREATE || r->op >= OP_MOVE ? answer : r->a;
    WPObject *obj = r->op != OP_DESTROY && h ? object( h ) : 0;
    printf( "wpshell: %s%s%s -> %lu%s%s%s\n", names[r->op <= OP_SHADOW ? r->op : 0],
            r->op == OP_CREATE ? " " : "", r->op == OP_CREATE ? r->s[0] : "", answer, obj ? " '" : "", obj ? _wpQueryTitle( obj ) : "", obj ? "'" : "" );
    if( obj ) _wpUnlockObject( obj );
    fflush( stdout );
}

static MRESULT EXPENTRY shell_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_WPS_REQUEST ) {
        /* Only the request the pipe's thread left, once. */
        if( !has_pending ) return( 0 );
        has_pending = 0;
        answer_of = carry_out( &pending );
        report( &pending, answer_of );
        DosPostEventSem( done );
        return( 0 );
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

/* The client's end closed, then the instance disconnected: disconnecting
 * first would throw away an answer not read yet (CP Reference,
 * DosDisConnectNPipe). */
static void until_closed( void )
{
    unsigned char rest[64];
    ULONG         got;
    while( !DosRead( pipe, rest, sizeof( rest ), &got ) && got > 0 ) {}
    DosDisConnectNPipe( pipe );
}

/* The pipe's thread: one request per connection, handed to the main
 * thread, until a stop request. */
static VOID APIENTRY serve( ULONG unused )
{
    static unsigned char msg[PIPE_BUFFER];
    REQUEST *r = &pending;
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    (void)unused;
    for( ;; ) {
        ULONG got = 0, answer = 0, wrote;
        if( DosConnectNPipe( pipe ) ) break;
        if( !DosRead( pipe, msg, sizeof( msg ), &got ) && parse( msg, got, r ) ) {
            if( r->op == OP_QUIT ) {
                answer = 1;
                DosWrite( pipe, &answer, 4, &wrote );
                until_closed();
                WinPostMsg( hwnd_shell, WM_QUIT, 0, 0 );
                break;
            }
            ULONG posts;
            DosResetEventSem( done, &posts );
            has_pending = 1;
            if( WinPostMsg( hwnd_shell, WM_WPS_REQUEST, 0, 0 ) && !DosWaitEventSem( done, SEM_INDEFINITE_WAIT ) )
                answer = answer_of;
            has_pending = 0;
        }
        DosWrite( pipe, &answer, 4, &wrote );
        until_closed();
    }
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
}

/* Every recorded object made or awakened: ADR-0130's records that no
 * process has made yet, and what was queued for the others. */
static ULONG awaken_all( void )
{
    static char keys[65536];
    char       *k;
    ULONG       n = 0;
    if( !PrfQueryProfileString( HINI_USERPROFILE, "WrpWPS:Objects", NULL, "", keys, sizeof( keys ) ) ) return( 0 );
    for( k = keys; *k; k += strlen( k ) + 1 ) {
        WPObject *obj = object( strtoul( k, NULL, 16 ) );
        if( obj ) { _wpUnlockObject( obj ); n++; }
    }
    return( n );
}

/* The installed applications (make -C apps install puts each in
 * C:\WARPINE\APPS\<NAME>\<NAME>.EXE) and their titles; an application
 * not listed is titled by its directory's name. */
#define APPS_DIR "C:\\WARPINE\\APPS"
static const struct { const char *dir, *title; } app_titles[] = {
    { "TEXTEDIT", "Text Editor" },
};

static int same_name( const char *a, const char *b )
{
    for( ; *a && *b; a++, b++ ) {
        char x = *a, y = *b;
        if( x >= 'a' && x <= 'z' ) x = (char)( x - 32 );
        if( y >= 'a' && y <= 'z' ) y = (char)( y - 32 );
        if( x != y ) return( 0 );
    }
    return( *a == *b );
}

/* A program object in Productivity (<WP_TOOLS>) for every installed
 * application, made or brought up to date at each start (CO_UPDATEIFEXISTS
 * by its object ID, <WARPINE_APP_<NAME>>); how many there are. */
static ULONG app_objects( void )
{
    HDIR         dir = HDIR_CREATE;
    FILEFINDBUF3 ff;
    ULONG        found = 1, n = 0, i;
    if( DosFindFirst( APPS_DIR "\\*", &dir, MUST_HAVE_DIRECTORY | FILE_DIRECTORY, &ff, sizeof( ff ), &found, FIL_STANDARD ) ) return( 0 );
    do {
        /* A program whose path does not fit CCHMAXPATH cannot be started:
         * its directory is skipped, never written past a buffer. */
        char        exe[CCHMAXPATH], setup[3 * CCHMAXPATH], id[CCHMAXPATHCOMP + 16];
        const char *title = ff.achName;
        FILESTATUS3 st;
        int         len;
        if( ff.achName[0] == '.' ) continue;
        len = snprintf( exe, sizeof( exe ), APPS_DIR "\\%s\\%s.EXE", ff.achName, ff.achName );
        if( len < 0 || (size_t)len >= sizeof( exe ) ) continue;
        if( DosQueryPathInfo( exe, FIL_STANDARD, &st, sizeof( st ) ) ) continue;
        for( i = 0; i < sizeof( app_titles ) / sizeof( app_titles[0] ); i++ )
            if( same_name( app_titles[i].dir, ff.achName ) ) title = app_titles[i].title;
        len = snprintf( id, sizeof( id ), "<WARPINE_APP_%s>", ff.achName );
        if( len < 0 || (size_t)len >= sizeof( id ) ) continue;
        len = snprintf( setup, sizeof( setup ), "EXENAME=%s;STARTUPDIR=" APPS_DIR "\\%s;OBJECTID=%s", exe, ff.achName, id );
        if( len < 0 || (size_t)len >= sizeof( setup ) ) continue;
        if( WinCreateObject( "WPProgram", (PSZ)title, setup, "<WP_TOOLS>", CO_UPDATEIFEXISTS ) ) n++;
    } while( found = 1, !DosFindNext( dir, &ff, sizeof( ff ), &found ) );
    DosFindClose( dir );
    return( n );
}

/* The program objects of applications no longer installed removed: every
 * object ID <WARPINE_APP_<NAME>> whose C:\WARPINE\APPS\<NAME>\<NAME>.EXE
 * is gone has its object freed (out of its folder and the profile); how
 * many were. A user's own objects never have these IDs. */
#define APP_ID_PREFIX "<WARPINE_APP_"
static ULONG stale_app_objects( void )
{
    static char keys[65536];
    char       *k;
    ULONG       n = 0;
    size_t      prefix = strlen( APP_ID_PREFIX );
    if( !PrfQueryProfileString( HINI_USERPROFILE, "WrpWPS:ObjectIDs", NULL, "", keys, sizeof( keys ) ) ) return( 0 );
    for( k = keys; *k; k += strlen( k ) + 1 ) {
        char        name[CCHMAXPATHCOMP], exe[CCHMAXPATH];
        size_t      len = strlen( k );
        FILESTATUS3 st;
        HOBJECT     h;
        WPObject   *obj;
        int         n_exe;
        if( len <= prefix + 1 || strncmp( k, APP_ID_PREFIX, prefix ) != 0 || k[len - 1] != '>' ) continue;
        if( len - prefix - 1 >= sizeof( name ) ) continue;
        memcpy( name, k + prefix, len - prefix - 1 );
        name[len - prefix - 1] = '\0';
        n_exe = snprintf( exe, sizeof( exe ), APPS_DIR "\\%s\\%s.EXE", name, name );
        if( n_exe < 0 || (size_t)n_exe >= sizeof( exe ) ) continue;
        if( !DosQueryPathInfo( exe, FIL_STANDARD, &st, sizeof( st ) ) ) continue;   /* still installed */
        if( !( h = WinQueryObject( k ) ) ) continue;
        if( ( obj = object( h ) ) != 0 ) {
            _wpUnlockObject( obj );
            if( _wpFree( obj ) ) n++;
        } else if( WinDestroyObject( h ) ) {
            n++;
        }
    }
    return( n );
}

/* The packages in C:\WARPINE\APPS (ADR-0165, item 7): a program object
 * each in Productivity, <WARPINE_WAP_<ID>> by its manifest's ID, titled by
 * its name and running the package; the objects of packages no longer
 * there removed first. *made gets how many objects there are, the result
 * how many were removed. */
#define WAP_ID_PREFIX "<WARPINE_WAP_"
#define MAX_PACKAGES  256
static ULONG package_objects( ULONG *made )
{
    static WRPPACKAGEINFO info[MAX_PACKAGES];
    static char           file[MAX_PACKAGES][CCHMAXPATH];
    static char           keys[65536];
    HDIR                  dir = HDIR_CREATE;
    FILEFINDBUF3          ff;
    ULONG                 found = 1, n = 0, removed = 0, i;
    char                 *k;
    size_t                prefix = strlen( WAP_ID_PREFIX );
    *made = 0;
    if( !DosFindFirst( APPS_DIR "\\*.WAP", &dir, FILE_NORMAL | FILE_READONLY | FILE_ARCHIVED, &ff, sizeof( ff ), &found, FIL_STANDARD ) ) {
        do {
            int len = snprintf( file[n], sizeof( file[n] ), APPS_DIR "\\%s", ff.achName );
            if( len < 0 || (size_t)len >= sizeof( file[n] ) ) continue;
            /* A name with a setup string's separator (';', ',', '>' ends
             * an object ID) would add keys of its own: left out (code
             * review 2026-12-06). */
            if( strpbrk( ff.achName, ";,>" ) ) continue;
            if( WrpQueryPackageInfo( file[n], &info[n] ) == NO_ERROR ) n++;
        } while( n < MAX_PACKAGES && ( found = 1, !DosFindNext( dir, &ff, sizeof( ff ), &found ) ) );
        DosFindClose( dir );
    }
    /* Objects of packages gone (a user's own objects never have these IDs). */
    if( PrfQueryProfileString( HINI_USERPROFILE, "WrpWPS:ObjectIDs", NULL, "", keys, sizeof( keys ) ) ) {
        for( k = keys; *k; k += strlen( k ) + 1 ) {
            size_t    len = strlen( k );
            HOBJECT   h;
            WPObject *obj;
            BOOL      there = FALSE;
            if( len <= prefix + 1 || strncmp( k, WAP_ID_PREFIX, prefix ) != 0 || k[len - 1] != '>' ) continue;
            for( i = 0; i < n && !there; i++ )
                there = strlen( info[i].szId ) == len - prefix - 1 && strncmp( k + prefix, info[i].szId, len - prefix - 1 ) == 0;
            if( there || !( h = WinQueryObject( k ) ) ) continue;
            if( ( obj = object( h ) ) != 0 ) {
                _wpUnlockObject( obj );
                if( _wpFree( obj ) ) removed++;
            } else if( WinDestroyObject( h ) ) {
                removed++;
            }
        }
    }
    for( i = 0; i < n; i++ ) {
        /* The file types it claims: its data files open with it (ADR-0165
         * addendum), "Open as" lists it. */
        char setup[2 * CCHMAXPATH + 2 * sizeof( info[i].szAssocType ) + 128];
        int  len = snprintf( setup, sizeof( setup ), "EXENAME=%s;OBJECTID=" WAP_ID_PREFIX "%s>;ASSOCTYPE=%s;ASSOCFILTER=%s",
                             file[i], info[i].szId, info[i].szAssocType, info[i].szAssocFilter );
        if( len < 0 || (size_t)len >= sizeof( setup ) ) continue;
        if( WinCreateObject( "WPProgram", (PSZ)info[i].szName, setup, "<WP_TOOLS>", CO_UPDATEIFEXISTS ) ) ( *made )++;
    }
    return( removed );
}

/* WPSHELL /Q: ask the running shell to stop. */
static int stop_shell( void )
{
    unsigned char msg[20] = { OP_QUIT };
    ULONG         answer = 0, got = 0;
    APIRET        rc = DosCallNPipe( WPS_PIPE, msg, sizeof( msg ), &answer, sizeof( answer ), &got, 5000 );
    printf( "wpshell: %s\n", rc == 0 && answer == 1 ? "stopped" : "no shell answered" );
    return( rc == 0 && answer == 1 ? 0 : 1 );
}

int main( int argc, char **argv )
{
    HAB  hab;
    HMQ  hmq;
    QMSG qmsg;
    TID  tid;
    ULONG made, apps, packages, removed;
    if( argc > 1 && ( strcmp( argv[1], "/Q" ) == 0 || strcmp( argv[1], "/q" ) == 0 ) ) return( stop_shell() );
    if( DosCreateNPipe( WPS_PIPE, &pipe, NP_ACCESS_DUPLEX, NP_WAIT | NP_TYPE_MESSAGE | NP_READMODE_MESSAGE | 1,
                        PIPE_BUFFER, PIPE_BUFFER, 0 ) ) {
        printf( "wpshell: another Workplace Shell serves this session\n" );
        return( 1 );
    }
    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    DosCreateEventSem( NULL, &done, 0, FALSE );
    WinRegisterClass( hab, SHELL_CLASS, shell_proc, 0, 0 );
    hwnd_shell = WinCreateWindow( HWND_OBJECT, SHELL_CLASS, "", 0, 0, 0, 0, 0, NULLHANDLE, HWND_TOP, 0, NULL, NULL );
    /* The SDK's classes, before any record names one. */
    somEnvironmentNew();
    WPTransientNewClass( WPTransient_MajorVersion, WPTransient_MinorVersion );
    WPProgramNewClass( WPProgram_MajorVersion, WPProgram_MinorVersion );
    WPShadowNewClass( WPShadow_MajorVersion, WPShadow_MinorVersion );
    WPDesktopNewClass( WPDesktop_MajorVersion, WPDesktop_MinorVersion );
    made = awaken_all();
    removed = stale_app_objects();
    apps = app_objects();
    removed += package_objects( &packages );
    if( !hwnd_shell || DosCreateThread( &tid, serve, 0, 0, 65536 ) ) {
        printf( "wpshell: cannot serve\n" );
        return( 1 );
    }
    printf( "wpshell: serving %s, %lu objects awake, %lu applications, %lu packages, %lu removed\n", WPS_PIPE, made, apps,
            packages, removed );
    fflush( stdout );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
    DosClose( pipe );
    WinDestroyWindow( hwnd_shell );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    printf( "wpshell: stopped\n" );
    return( 0 );
}
