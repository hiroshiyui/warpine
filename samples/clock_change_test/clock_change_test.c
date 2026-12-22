/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * clock_change_test.c - waits and the date while the host's clock changes
 *
 *   jump  The integration test moves the host's clock (an hour or more,
 *         on or back) while the program waits. A sleep of the machine
 *         looks the same: the date is later, the time counted is not.
 *         For each of two jumps the program writes "ready <n>" and then
 *         waits WAIT_MS in DosSleep (one thread), in DosWaitEventSem's
 *         timeout (another) and in WinGetMsg (this one), while a
 *         DosStartTimer and a WinStartTimer tick. Every wait must take the
 *         time it was asked for, each timer keep its pace, the date follow
 *         the clock, and QSV_MS_COUNT and DosTmrQueryTime not.
 *   zone  Writes "ready 1" and reads DosGetDateTime until its time zone
 *         is another (the test changes the host's): the local time must
 *         have moved by the difference.
 *
 * Checks are "<name> OK" / "<name> FAIL: got <value>" lines; the exit code
 * is the number of failed ones.
 */
#define INCL_DOS
#define INCL_DOSERRORS
#define INCL_WIN
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define WAIT_MS     2000
/* What a loaded machine may add to a wait. */
#define LATE_MS     1500
#define TICK_MS     100
#define TICKS_MIN   ( WAIT_MS / TICK_MS / 2 )
#define TICKS_MAX   ( ( WAIT_MS + LATE_MS ) / TICK_MS + 2 )
#define MOVED_SECS  1800L
#define ZONE_WAIT_MS 60000

/* DosTmrQueryFreq / DosTmrQueryTime: not in every header. */
APIRET APIENTRY DosTmrQueryFreq( PULONG freq );
APIRET APIENTRY DosTmrQueryTime( PQWORD time );

static int failed;
static HEV never;
static ULONG slept_ms, waited_ms;
static APIRET wait_rc;

static void check( const char *name, int ok, long got )
{
    if( ok ) printf( "%s OK\n", name );
    else { printf( "%s FAIL: got %ld\n", name, got ); failed++; }
    fflush( stdout );
}

static ULONG ms_count( void )
{
    ULONG ms = 0;
    DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &ms, sizeof( ms ) );
    return ms;
}

static ULONG unix_secs( void )
{
    ULONG s = 0;
    DosQuerySysInfo( QSV_TIME_LOW, QSV_TIME_LOW, &s, sizeof( s ) );
    return s;
}

/* The counter of DosTmrQueryTime in milliseconds. */
static ULONG counter_ms( void )
{
    ULONG freq = 1;
    QWORD t;
    memset( &t, 0, sizeof( t ) );
    DosTmrQueryFreq( &freq );
    DosTmrQueryTime( &t );
    return (ULONG)( ( ( (unsigned long long)t.ulHi << 32 ) | t.ulLo ) * 1000 / freq );
}

static VOID APIENTRY sleeper( ULONG arg )
{
    ULONG t0 = ms_count();
    arg = arg;
    DosSleep( WAIT_MS );
    slept_ms = ms_count() - t0;
}

static VOID APIENTRY waiter( ULONG arg )
{
    ULONG t0 = ms_count();
    arg = arg;
    wait_rc = DosWaitEventSem( never, WAIT_MS );
    waited_ms = ms_count() - t0;
}

static int in_time( ULONG ms )
{
    return ms + 50 >= WAIT_MS && ms <= WAIT_MS + LATE_MS;
}

static void one_jump( HAB hab, HMQ hmq, int n, int forward )
{
    HEV    ticks;
    HTIMER timer;
    TID    t1, t2;
    QMSG   q;
    ULONG  posts = 0, pm_ticks = 0, t0, c0, s0, elapsed, pm_timer;
    long   moved;

    DosCreateEventSem( NULL, &ticks, DC_SEM_SHARED, FALSE );
    check( "the DOS timer starts", DosStartTimer( TICK_MS, (HSEM)ticks, &timer ) == NO_ERROR, 0 );
    pm_timer = WinStartTimer( hab, NULLHANDLE, 0, TICK_MS );
    check( "the PM timer starts", pm_timer != 0, 0 );
    WinPostQueueMsg( hmq, WM_USER, 0, 0 );
    while( WinGetMsg( hab, &q, NULLHANDLE, 0, 0 ) && q.msg != WM_USER ) ;
    DosResetEventSem( ticks, &posts );
    posts = 0;
    t0 = ms_count();
    c0 = counter_ms();
    s0 = unix_secs();
    DosCreateThread( &t1, sleeper, 0, 0, 16384 );
    DosCreateThread( &t2, waiter, 0, 0, 16384 );
    printf( "ready %d\n", n );
    fflush( stdout );
    while( ms_count() - t0 < WAIT_MS && WinGetMsg( hab, &q, NULLHANDLE, 0, 0 ) )
        if( q.msg == WM_TIMER ) pm_ticks++;
    elapsed = ms_count() - t0;
    DosQueryEventSem( ticks, &posts );
    moved = (long)( unix_secs() - s0 );
    DosWaitThread( &t1, DCWW_WAIT );
    DosWaitThread( &t2, DCWW_WAIT );

    check( "the date follows the clock", forward ? moved > MOVED_SECS : moved < -MOVED_SECS, moved );
    check( "QSV_MS_COUNT does not", in_time( elapsed ), (long)elapsed );
    elapsed = counter_ms() - c0;
    check( "nor DosTmrQueryTime", elapsed + 50 >= WAIT_MS && elapsed <= WAIT_MS + 2 * LATE_MS, (long)elapsed );
    check( "DosSleep takes its time", in_time( slept_ms ), (long)slept_ms );
    check( "DosWaitEventSem times out", wait_rc == ERROR_TIMEOUT, (long)wait_rc );
    check( "after its time", in_time( waited_ms ), (long)waited_ms );
    check( "DosStartTimer keeps its pace", posts >= TICKS_MIN && posts <= TICKS_MAX, (long)posts );
    check( "WinStartTimer keeps its pace", pm_ticks >= TICKS_MIN && pm_ticks <= TICKS_MAX, (long)pm_ticks );
    WinStopTimer( hab, NULLHANDLE, pm_timer );
    DosStopTimer( timer );
    DosCloseEventSem( ticks );
}

#define WEEK_MINUTES ( 7 * 24 * 60L )

/* Minutes since the week began: a month's end changes nothing. */
static long minutes_of( const DATETIME *dt )
{
    return ( dt->weekday * 24L + dt->hours ) * 60 + dt->minutes;
}

static void zone_change( void )
{
    DATETIME a, b;
    long     moved, want;
    ULONG    t0 = ms_count();

    DosGetDateTime( &a );
    printf( "ready 1\n" );
    fflush( stdout );
    do {
        DosSleep( 50 );
        DosGetDateTime( &b );
    } while( b.timezone == a.timezone && ms_count() - t0 < ZONE_WAIT_MS );
    check( "the time zone is another", b.timezone != a.timezone, b.timezone );
    moved = minutes_of( &b ) - minutes_of( &a );
    /* Over the week's end: two zones are never half a week apart. */
    if( moved > WEEK_MINUTES / 2 ) moved -= WEEK_MINUTES;
    if( moved < -WEEK_MINUTES / 2 ) moved += WEEK_MINUTES;
    want = (long)a.timezone - b.timezone;
    check( "the local time moved with it", moved >= want && moved <= want + 1, moved );
}

int main( int argc, char *argv[] )
{
    HAB hab;
    HMQ hmq;
    if( argc > 1 && strcmp( argv[1], "zone" ) == 0 ) {
        zone_change();
    } else {
        hab = WinInitialize( 0 );
        hmq = WinCreateMsgQueue( hab, 0 );
        DosCreateEventSem( NULL, &never, 0, FALSE );
        one_jump( hab, hmq, 1, 1 );
        one_jump( hab, hmq, 2, 0 );
        WinDestroyMsgQueue( hmq );
        WinTerminate( hab );
    }
    printf( "clock_change_test: %d failed\n", failed );
    return failed;
}
