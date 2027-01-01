/* SPDX-License-Identifier: GPL-3.0-or-later */
/* samples/thread_end_test - WrpAtThreadEnd (WARPINE.67, ADR-0248), by Open
 * Watcom and, as a WE program (we.mk), by GCC or clang. It prints an ok or
 * FAIL line for each check:
 *   - a thread that returns runs its routines, the newest first, each with
 *     its argument, on that thread, its message queue still there; one of
 *     them may end with DosExit( EXIT_THREAD ), another add one more;
 *   - so does one that calls DosExit( EXIT_THREAD );
 *   - DosWaitThread returns after them;
 *   - one that ends in a critical section leaves it first: its routines may
 *     wait for other threads;
 *   - one that DosKillThread ends runs none;
 *   - routines are each thread's own; one at address 0 is refused, and so
 *     is the 1025th;
 *   - thread 1 ending as the last runs its own before the exit list, which
 *     prints the last lines; the process's exit code is thread 1's. */
#define INCL_DOS
#define INCL_DOSERRORS
#define INCL_WIN
#include <os2.h>
#include <stdio.h>
#include <string.h>

#ifdef __x86_64__
typedef ULONG_PTR WORD_ARG;
#define WIDE( n ) ( ( (ULONG_PTR)0x12345678 << 32 ) | (n) )
#define THREAD( f ) (f)
#else
typedef ULONG WORD_ARG;
typedef VOID APIENTRY FNTHREADEND( PVOID );
typedef FNTHREADEND *PFNTHREADEND;
APIRET APIENTRY WrpAtThreadEnd( PFNTHREADEND pfn, PVOID pArg );
#define WIDE( n ) (n)
#define THREAD( f ) ( (PFNTHREAD)(f) )
#endif

#define STACK     0x10000
#define MOST      1024
#define EXIT_CODE 7

static int failed;
static char said[64];
static TID ran_on;
static int queue_there;
static HAB hab;
static HMQ hmq;

static void check( int ok, const char *what )
{
    printf( "%s %s\n", ok ? "ok  " : "FAIL", what );
    fflush( stdout );
    if( !ok ) failed++;
}

static TID self( void )
{
    PTIB tib;
    PPIB pib;
    DosGetInfoBlocks( &tib, &pib );
    return tib->tib_ptib2->tib2_ultid;
}

/* Note the letter in the argument's low byte, and whether all of it came. */
static VOID APIENTRY note( PVOID arg )
{
    char c[2];
    c[0] = (char)( (WORD_ARG)arg & 0xFF );
    c[1] = '\0';
    if( (WORD_ARG)arg != WIDE( (WORD_ARG)c[0] ) ) c[0] = '?';
    strcat( said, c );
    ran_on = self();
}

static VOID APIENTRY note_and_exit( PVOID arg )
{
    note( arg );
    DosExit( EXIT_THREAD, 0 );
}

static VOID APIENTRY note_and_add( PVOID arg )
{
    QMSG qmsg;
    note( arg );
    queue_there = WinPostQueueMsg( hmq, WM_USER, 0, 0 )
               && WinPeekMsg( hab, &qmsg, 0, WM_USER, WM_USER, PM_REMOVE );
    WrpAtThreadEnd( note, (PVOID)WIDE( 'z' ) );
}

static void APIENTRY returns( WORD_ARG arg )
{
    (void)arg;
    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    WrpAtThreadEnd( note, (PVOID)WIDE( 'a' ) );
    WrpAtThreadEnd( note_and_exit, (PVOID)WIDE( 'b' ) );
    WrpAtThreadEnd( note_and_add, (PVOID)WIDE( 'c' ) );
}

/* End the thread from far down its stack. */
static int deep( int n )
{
    volatile char room[1000];
    room[n] = (char)n;
    if( n == 0 ) DosExit( EXIT_THREAD, 3 );
    return n == 0 ? 0 : deep( n - 1 ) + room[n];
}

static void APIENTRY exits( WORD_ARG arg )
{
    (void)arg;
    WrpAtThreadEnd( note, (PVOID)WIDE( 'e' ) );
    WrpAtThreadEnd( note, (PVOID)WIDE( 'x' ) );
    deep( 20 );
}

static volatile int waiting, answered;
static void APIENTRY is_killed( WORD_ARG arg )
{
    (void)arg;
    WrpAtThreadEnd( note, (PVOID)WIDE( 'k' ) );
    waiting = 1;
    for( ;; ) DosSleep( 10 );
}

/* Wait for thread 1's answer, for 2 seconds. */
static VOID APIENTRY ask( PVOID arg )
{
    int i;
    (void)arg;
    waiting = 1;
    for( i = 0; i < 400 && !answered; i++ ) DosSleep( 5 );
    strcpy( said, answered ? "answered" : "not" );
}

static void APIENTRY ends_in_a_section( WORD_ARG arg )
{
    (void)arg;
    WrpAtThreadEnd( ask, NULL );
    DosEnterCritSec();
    DosExit( EXIT_THREAD, 0 );
}

static APIRET last_rc;
static int added;
static void APIENTRY many( WORD_ARG arg )
{
    (void)arg;
    while( ( last_rc = WrpAtThreadEnd( note, (PVOID)WIDE( 'm' ) ) ) == NO_ERROR ) added++;
    /* They do not run: the process's thread 1 ends this one. */
    waiting = 1;
    for( ;; ) DosSleep( 10 );
}

static VOID APIENTRY at_exit( ULONG tc )
{
    check( tc == TC_EXIT && !strcmp( said, "l" ), "the last thread's routines run before the exit list" );
    printf( "thread_end_test: %s\n", failed ? "failed" : "done" );
    fflush( stdout );
    DosExitList( EXLST_EXIT, 0 );
}

static TID run( void ( APIENTRY *f )( WORD_ARG ), int wait )
{
    TID tid = 0;
    said[0] = '\0';
    waiting = 0;
    DosCreateThread( &tid, THREAD( f ), 0, CREATE_READY, STACK );
    if( wait ) DosWaitThread( &tid, DCWW_WAIT );
    else while( !waiting ) DosSleep( 5 );
    return tid;
}

int main( void )
{
    TID tid = run( returns, 1 );
    check( !strcmp( said, "czba" ), "a thread that returns runs its routines, the newest first" );
    check( ran_on == tid, "on that thread" );
    check( queue_there, "which still has its message queue" );

    tid = run( exits, 1 );
    check( !strcmp( said, "xe" ) && ran_on == tid, "so does one that calls DosExit" );

    tid = run( ends_in_a_section, 0 );
    answered = 1;
    DosWaitThread( &tid, DCWW_WAIT );
    check( !strcmp( said, "answered" ), "one that ends in a critical section leaves it before they run" );

    tid = run( is_killed, 0 );
    DosKillThread( tid );
    DosWaitThread( &tid, DCWW_WAIT );
    check( said[0] == '\0', "one that is killed runs none" );

    check( WrpAtThreadEnd( NULL, NULL ) == ERROR_INVALID_PARAMETER, "no routine: ERROR_INVALID_PARAMETER" );
    tid = run( many, 0 );
    check( added == MOST && last_rc == ERROR_NOT_ENOUGH_MEMORY, "the 1025th: ERROR_NOT_ENOUGH_MEMORY" );
    DosKillThread( tid );
    DosWaitThread( &tid, DCWW_WAIT );

    said[0] = '\0';
    WrpAtThreadEnd( note, (PVOID)WIDE( 'l' ) );
    DosExitList( EXLST_ADD, at_exit );
    DosExit( EXIT_THREAD, EXIT_CODE );
    return 1;
}
