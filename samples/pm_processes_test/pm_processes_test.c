/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_processes_test.c - programs to be ended in the process manager
 * (Warpine, ADR-0231)
 *
 * The program runs itself again in several modes, told apart by the first
 * word of the command line read from pib_pchcmd:
 *   - (none): starts "parent A", "parent B", "quiet", "hang" and "refuse",
 *     in this order, and prints which of them ends, until all have.
 *   - "family": a package's program: starts "quiet" and is "refuse".
 *   - "parent X": no window; starts "kid X" and sleeps.
 *   - "starter": no window; starts the package C:\FAMILY.WAP, which has this
 *     program, as "family", and sleeps.
 *   - "quiet" and "kid X": no window; sleep. Their exit list says that they
 *     ended in order, which a program ended by force does not. A kid leaves
 *     a file KID_X.TXT too: its output goes by way of its parent, which may
 *     have ended.
 *   - "hang": a window whose procedure never returns, with a message left
 *     in its queue.
 *   - "refuse": a window that says that it was asked to close, and does
 *     not. It also does all a program can to open the process manager:
 *     that key and that menu command, as messages.
 */
#define INCL_WIN
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <string.h>

#define PREFIX       "pm_processes_test: "
#define CHILDREN     5
#define WM_HANG      ( WM_USER + 1 )
#define TRY_TIMER    1
#define TRY_EVERY    200        /* ms */
#define ESC_SCANCODE 1
/* The menu command of the process manager: past the 16 bits of a menu
 * item's identity, so no item of a program's has it. */
#define SC_PROCESSES 0x10001L

static char  exe_path[CCHMAXPATH];
static const char *mode;

/* One write for a line, so that those of several programs stay whole. */
static void say( const char *a, const char *b )
{
    char  line[120];
    ULONG written;
    strcpy( line, PREFIX );
    strcat( line, a );
    strcat( line, b );
    strcat( line, "\r\n" );
    DosWrite( 1, line, strlen( line ), &written );
}

static void append_number( char *to, ULONG n )
{
    char tmp[12], *p = tmp + sizeof( tmp ) - 1;
    *p = '\0';
    do { *--p = (char)( '0' + n % 10 ); n /= 10; } while( n );
    strcat( to, p );
}

static PID start( const char *program, const char *args )
{
    char        line[CCHMAXPATH + 40], failed[CCHMAXPATH];
    RESULTCODES codes;
    memset( line, 0, sizeof( line ) );
    strcpy( line, program );
    strcpy( line + strlen( line ) + 1, args );
    if( DosExecPgm( failed, sizeof( failed ), EXEC_ASYNCRESULT, line, NULL, &codes, program ) != NO_ERROR ) {
        say( args, ": FAIL not started" );
        return 0;
    }
    return codes.codeTerminate;
}

static PID start_self( const char *args )
{
    return start( exe_path, args );
}

static void sleep_on( void )
{
    for( ;; ) DosSleep( 1000 );
}

/* ---------- without a window ---------- */

static VOID APIENTRY at_exit( ULONG why )
{
    char  name[] = "\\KID_?.TXT";
    HFILE file;
    ULONG action;
    if( strncmp( mode, "kid ", 4 ) == 0 && why == TC_KILLPROCESS ) {
        name[5] = mode[4];
        DosOpen( name, &file, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW,
                 OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL );
    }
    say( mode, why == TC_KILLPROCESS ? ": ended in order, as asked" : ": ended by itself" );
    DosExitList( EXLST_EXIT, NULL );
}

static void quiet_main( void )
{
    DosExitList( EXLST_ADD, at_exit );
    sleep_on();
}

static void parent_main( void )
{
    char kid[16];
    strcpy( kid, "kid" );
    strcat( kid, mode + strlen( "parent" ) );
    start_self( kid );
    sleep_on();
}

/* ---------- with one ---------- */

static MRESULT EXPENTRY hang_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    if( msg == WM_HANG ) {
        WinPostMsg( hwnd, WM_USER, 0, 0 );
        sleep_on();
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static MRESULT EXPENTRY refuse_proc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    HWND frame = WinQueryWindow( hwnd, QW_PARENT );
    switch( msg ) {
    case WM_CLOSE:
        say( mode, ": asked to close, and does not" );
        return 0;
    case WM_TIMER: {
        MPARAM key = MPFROMSH2CH( KC_VIRTUALKEY | KC_SCANCODE | KC_CTRL | KC_SHIFT, 1, ESC_SCANCODE );
        MPARAM vk = MPFROM2SHORT( 0, VK_ESC );
        WinPostMsg( frame, WM_CHAR, key, vk );
        WinPostMsg( WinQueryActiveWindow( HWND_DESKTOP ), WM_CHAR, key, vk );
        WinPostMsg( frame, WM_SYSCOMMAND, (MPARAM)SC_PROCESSES, MPFROM2SHORT( CMDSRC_MENU, FALSE ) );
        return 0;
    }
    }
    return WinDefWindowProc( hwnd, msg, mp1, mp2 );
}

static void window_main( PFNWP proc, BOOL hangs )
{
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    ULONG fl = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER;
    HWND  client, frame;
    QMSG  qmsg;
    WinRegisterClass( hab, "Processes", proc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, "Processes", mode, 0, NULLHANDLE, 1, &client );
    WinSetWindowPos( frame, HWND_TOP, hangs ? 20 : 620, 20, 380, 120, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    if( hangs ) WinPostMsg( client, WM_HANG, 0, 0 );
    else WinStartTimer( hab, client, TRY_TIMER, TRY_EVERY );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );
    /* The desktop ends. */
    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
}

/* ---------- the one that starts them ---------- */

static int start_main( void )
{
    static const char *const modes[CHILDREN] = { "parent A", "parent B", "quiet", "hang", "refuse" };
    PID         pids[CHILDREN], ended;
    RESULTCODES codes;
    int         i, left;
    for( i = 0; i < CHILDREN; i++ ) pids[i] = start_self( modes[i] );
    for( left = CHILDREN; left > 0; left-- ) {
        if( DosWaitChild( DCWA_PROCESS, DCWW_WAIT, &codes, &ended, 0 ) != NO_ERROR ) {
            say( "DosWaitChild", ": FAIL" );
            return 1;
        }
        for( i = 0; i < CHILDREN; i++ ) {
            if( pids[i] == ended ) {
                char how[40];
                strcpy( how, " has ended, code " );
                append_number( how, codes.codeTerminate );
                say( modes[i], how );
            }
        }
    }
    say( "all", " have ended" );
    return 0;
}

int main( void )
{
    PTIB ptib;
    PPIB ppib;
    DosGetInfoBlocks( &ptib, &ppib );
    mode = ppib->pib_pchcmd + strlen( ppib->pib_pchcmd ) + 1;
    while( *mode == ' ' ) mode++;
    DosQueryModuleName( ppib->pib_hmte, sizeof( exe_path ), exe_path );
    if( *mode == '\0' ) return start_main();
    if( strncmp( mode, "parent", 6 ) == 0 ) parent_main();
    if( strcmp( mode, "quiet" ) == 0 || strncmp( mode, "kid", 3 ) == 0 ) quiet_main();
    if( strcmp( mode, "starter" ) == 0 ) {
        start( "C:\\FAMILY.WAP", "family" );
        quiet_main();
    }
    if( strcmp( mode, "family" ) == 0 ) start_self( "quiet" );
    window_main( strcmp( mode, "hang" ) == 0 ? hang_proc : refuse_proc, strcmp( mode, "hang" ) == 0 );
    return 0;
}
