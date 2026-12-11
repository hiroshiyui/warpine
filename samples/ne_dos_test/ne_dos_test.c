/*
 * ne_dos_test.c — 16-bit DOSCALLS from a 16-bit OS/2 program built with
 * Open Watcom's 16-bit C runtime (wcl -bt=os2).
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * Processes, time and errors (ne_proc16.rs): DosGetDateTime, DosSleep,
 * DosGetPrty / DosSetPrty, DosGetPPID, DosErrClass, DosError,
 * DosMemAvail, DosQSysInfo, DosEnterCritSec / DosExitCritSec, DosBeep,
 * DosExecPgm (synchronous, and asynchronous with DosCwait), DosKillProcess;
 * DosCreateThread (ne_thread16.rs): a thread ending with DosExit(EXIT_THREAD)
 * and one returning from its function; OS/2 1.x semaphores (sem16.rs): RAM
 * semaphores, a timer, DosMuxSemWait, a system semaphore a child clears;
 * modules and resources (ne_mod16.rs): DOSCALLS loaded and called through
 * DosGetProcAddr, an RCDATA resource (ne_dos_test.rc); 1.x signals and exit
 * lists (ne_signal16.rs): a process-flag and a Ctrl+C handler, DosHoldSignal,
 * two exit-list routines (their lines come after \"done\"); file calls
 * (ne_fileinfo16.rs): handles, locks, path information, a pipe, DosCopy …;
 * extended attributes (ne_ea16.rs): DosOpen2, DosQPathInfo level 3,
 * DosEnumAttribute, DosFindFirst2 level 2, DosMkDir2; ne_misc16.rs: async
 * I/O, suballocation, DosFileIO, device and file-system queries;
 * ne_que16.rs: a queue round trip, the NLS calls, DosSetProcCp;
 * ne_shell16.rs: profiles (user and private) and the switch list.
 * Run as "ne_dos_test child N" it exits with code N; "ne_dos_test wait"
 * sleeps until killed. Output lines are "ne_dos_test: <check>: ok" (or
 * FAIL); the exit code is the failures.
 */
#define INCL_DOS
#define INCL_DOSERRORS
#define INCL_WINSHELLDATA
#define INCL_WINSWITCHLIST
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define SYS_SEM             "\\SEM\\NEDOSTEST"
/* Cleared by the "flagged" child once its flag handler is set. */
#define FLAG_SEM            "\\SEM\\NEDOSFLG"
/* The flag's argument the parent sends, which the child exits with. */
#define FLAG_ARG            77

/* Not in Open Watcom's 1.x headers: the values of the 32-bit ones. */
#define ERRCLASS_NOTFOUND   8
#define HARDERROR_ENABLE    1
#define TC_EXIT             0
#define TC_KILLPROCESS      3
#define DKP_PROCESS         1
#define CSEM_PUBLIC         1
#define RT_RCDATA           9
#define ERROR_PROC_NOT_FOUND 127

/* DosFileLocks takes two LONGs, offset and range, for each. */
typedef struct { LONG lOffset; LONG lRange; } FILELOCK;
/* DosReadQueue's QUEUERESULT: the writer's process and the event code. */
typedef struct { USHORT pidProcess; USHORT usEventCode; } QUEUERESULT;

static int checks, failures;

/* Two threads (ne_thread16.rs): one ends with DosExit(EXIT_THREAD), the
   other by returning from its function. Their stacks are in DGROUP, so SS
   is DS, as the small model wants. */
static char stack1[2048], stack2[2048];
static volatile int ran1, ran2;

/* The runtime's stack check compares SP with the main stack's limit;
   these threads run on stacks of their own (_beginthread would set it). */
#pragma off (check_stack)
static VOID FAR thread_exits( VOID )
{
    ran1 = 1;
    DosExit( EXIT_THREAD, 0 );
}

static VOID FAR thread_returns( VOID )
{
    ran2 = 1;
}

/* OS/2 1.x semaphores (sem16.rs): a RAM semaphore another thread clears. */
static ULONG ramsem, ramsem2;
static char stack3[2048];

static VOID FAR thread_clears( VOID )
{
    DosSleep( 50L );
    DosSemClear( &ramsem );
    DosExit( EXIT_THREAD, 0 );
}
#pragma on (check_stack)

/* OS/2 1.x signals and exit lists (ne_signal16.rs). */
static volatile USHORT flag_arg, flag_num, ctrlc_num;

static VOID PASCAL FAR flag_handler( USHORT arg, USHORT num )
{
    flag_arg = arg;
    flag_num = num;
}

static VOID PASCAL FAR ctrlc_handler( USHORT arg, USHORT num )
{
    (void)arg;
    ctrlc_num = num;
}

static void say( const char *text )
{
    USHORT written;
    DosWrite( 1, (PVOID)text, strlen( text ), &written );
}

/* The exit list runs after main returns: the first routine ends with
   DosExitList(EXLST_EXIT), the second by returning. */
static VOID PASCAL FAR exit_first( USHORT tc )
{
    say( tc == 0 ? "ne_dos_test: exit routine 1 (TC_EXIT): ok\n" : "ne_dos_test: exit routine 1: FAIL\n" );
    DosExitList( EXLST_EXIT, NULL );
}

static VOID PASCAL FAR exit_second( USHORT tc )
{
    say( tc == 0 ? "ne_dos_test: exit routine 2 (returns): ok\n" : "ne_dos_test: exit routine 2: FAIL\n" );
}

/* Wait up to two seconds for *flag. */
static int wait_for( volatile int *flag )
{
    int i;
    for( i = 0; i < 200 && !*flag; i++ ) DosSleep( 10L );
    return *flag;
}

static void check( const char *what, long got, long want )
{
    checks++;
    if( got == want ) {
        printf( "ne_dos_test: %s: ok\n", what );
    } else {
        failures++;
        printf( "ne_dos_test: %s: FAIL got %ld want %ld\n", what, got, want );
    }
}

/* "prog\0arg1 arg2\0\0", as DosExecPgm takes its arguments. */
static void exec_args( char *buf, const char *prog, const char *args )
{
    strcpy( buf, prog );
    strcpy( buf + strlen( prog ) + 1, args );
    buf[strlen( prog ) + 1 + strlen( args ) + 1] = '\0';
}

int main( int argc, char **argv )
{
    DATETIME    dt;
    USHORT      prty, ppid, cls, act, loc, maxpath;
    ULONG       avail;
    PIDINFO     pi;
    RESULTCODES res;
    PID         child, got;
    char        fail[64], args[128];

    if( argc >= 3 && strcmp( argv[1], "child" ) == 0 ) {
        return atoi( argv[2] );
    }
    if( argc >= 2 && strcmp( argv[1], "semclear" ) == 0 ) {
        HSEM hs;
        if( DosOpenSem( &hs, SYS_SEM ) != 0 ) return 2;
        return DosSemClear( hs ) == 0 ? 0 : 3;
    }
    if( argc >= 2 && strcmp( argv[1], "flagged" ) == 0 ) {
        /* Set a handler of flag B, say so, and exit with the argument the
           parent's DosFlagProcess brings (another process's flag). */
        PFNSIGHANDLER prev;
        USHORT        prev_action;
        HSEM          ready;
        int           i;
        if( DosSetSigHandler( flag_handler, &prev, &prev_action, SIGA_ACCEPT, SIG_PFLG_B ) != 0 ) return 2;
        if( DosOpenSem( &ready, FLAG_SEM ) != 0 ) return 3;
        DosSemClear( ready );
        for( i = 0; i < 500 && !flag_num; i++ ) DosSleep( 10L );
        return flag_num == SIG_PFLG_B ? flag_arg : 4;
    }
    if( argc >= 2 && strcmp( argv[1], "wait" ) == 0 ) {
        DosSleep( 10000L );
        return 1;
    }

    check( "DosGetDateTime", DosGetDateTime( &dt ), 0 );
    check( "-> a plausible date", dt.year >= 2024 && dt.month >= 1 && dt.month <= 12, 1 );
    check( "DosSleep", DosSleep( 10L ), 0 );
    check( "DosGetPrty", DosGetPrty( PRTYS_PROCESS, &prty, 0 ), 0 );
    check( "-> regular class", prty >> 8, PRTYC_REGULAR );
    check( "DosSetPrty", DosSetPrty( PRTYS_PROCESS, PRTYC_NOCHANGE, 0, 0 ), 0 );
    DosGetPID( &pi );
    check( "DosGetPPID of this process", DosGetPPID( pi.pid, &ppid ), 0 );
    check( "-> its parent", ppid, pi.pidParent );
    check( "DosGetPPID of another", DosGetPPID( pi.pid + 1, &ppid ), ERROR_INVALID_PROCID );
    check( "DosErrClass", DosErrClass( ERROR_FILE_NOT_FOUND, &cls, &act, &loc ), 0 );
    check( "-> not found", cls, ERRCLASS_NOTFOUND );
    check( "DosError", DosError( HARDERROR_ENABLE ), 0 );
    check( "DosMemAvail", DosMemAvail( &avail ), 0 );
    check( "-> some free memory", avail > 65536L, 1 );
    check( "DosQSysInfo", DosQSysInfo( 0, (PBYTE)&maxpath, sizeof( maxpath ) ), 0 );
    check( "-> the maximum path length", maxpath, 260 );
    check( "DosEnterCritSec", DosEnterCritSec(), 0 );
    check( "DosExitCritSec", DosExitCritSec(), 0 );
    check( "DosBeep", DosBeep( 440, 10 ), 0 );

    {
        TID tid1 = 0, tid2 = 0;
        check( "DosCreateThread", DosCreateThread( thread_exits, &tid1, (PBYTE)stack1 + sizeof( stack1 ) ), 0 );
        check( "-> a new thread ID", tid1 > 1, 1 );
        check( "-> it ran (DosExit(EXIT_THREAD))", wait_for( &ran1 ), 1 );
        check( "DosCreateThread (a function that returns)",
               DosCreateThread( thread_returns, &tid2, (PBYTE)stack2 + sizeof( stack2 ) ), 0 );
        check( "-> it ran and ended", wait_for( &ran2 ), 1 );
        check( "-> the process goes on", DosSleep( 50L ), 0 );
    }

    {
        TID         tid;
        HTIMER      ht;
        MUXSEMLIST  ml;
        USHORT      index = 0xFFFF;
        HSYSSEM     hs;

        DosSemSet( &ramsem );
        DosCreateThread( thread_clears, &tid, (PBYTE)stack3 + sizeof( stack3 ) );
        check( "DosSemWait (another thread clears it)", DosSemWait( &ramsem, 5000L ), 0 );
        check( "DosSemRequest", DosSemRequest( &ramsem, 0L ), 0 );
        check( "-> again: taken", DosSemRequest( &ramsem, 0L ), ERROR_SEM_TIMEOUT );
        check( "DosSemClear", DosSemClear( &ramsem ), 0 );
        DosSemSet( &ramsem );
        check( "DosTimerAsync", DosTimerAsync( 30L, &ramsem, &ht ), 0 );
        check( "-> it clears the semaphore", DosSemWait( &ramsem, 5000L ), 0 );
        DosSemSet( &ramsem );
        ramsem2 = 0;
        ml.cmxs = 2;
        ml.amxs[0].zero = 0; ml.amxs[0].hsem = &ramsem;
        ml.amxs[1].zero = 0; ml.amxs[1].hsem = &ramsem2;
        check( "DosMuxSemWait", DosMuxSemWait( &index, &ml, 0L ), 0 );
        check( "-> the clear one", index, 1 );
        DosSemClear( &ramsem );

        check( "DosCreateSem", DosCreateSem( CSEM_PUBLIC, &hs, SYS_SEM ), 0 );
        check( "-> the name is taken", DosCreateSem( CSEM_PUBLIC, &hs, SYS_SEM ), ERROR_ALREADY_EXISTS );
        DosSemSet( hs );
        exec_args( args, argv[0], "semclear" );
        DosExecPgm( fail, sizeof( fail ), EXEC_ASYNC, args, NULL, &res, argv[0] );
        check( "DosSemWait (a child process clears it)", DosSemWait( hs, 10000L ), 0 );
        check( "DosCloseSem", DosCloseSem( hs ), 0 );
    }

    {
        HMODULE  hmod;
        PFN      pfn;
        PIDINFO  pi2;
        SEL      sel;
        char     name[260];
        USHORT   type;

        check( "DosLoadModule (DOSCALLS)", DosLoadModule( fail, sizeof( fail ), "DOSCALLS", &hmod ), 0 );
        check( "DosGetProcAddr by name", DosGetProcAddr( hmod, "DOSGETPID", &pfn ), 0 );
        check( "-> the call works through it", ((USHORT (APIENTRY *)( PPIDINFO ))pfn)( &pi2 ) == 0 && pi2.pid == pi.pid, 1 );
        check( "DosGetProcAddr by \"#n\"", DosGetProcAddr( hmod, "#94", &pfn ), 0 );
        check( "DosGetProcAddr of a call Warpine lacks", DosGetProcAddr( hmod, "DOSPORTACCESS", &pfn ), ERROR_PROC_NOT_FOUND );
        check( "DosGetModName", DosGetModName( hmod, sizeof( name ), name ), 0 );
        check( "-> DOSCALLS.DLL", strstr( name, "DOSCALLS" ) != NULL, 1 );
        check( "DosFreeModule", DosFreeModule( hmod ), 0 );
        check( "DosLoadModule of no module", DosLoadModule( fail, sizeof( fail ), "NOSUCHDL", &hmod ), ERROR_FILE_NOT_FOUND );
        check( "-> named in the failure buffer", strcmp( fail, "NOSUCHDL" ), 0 );
        check( "DosGetResource", DosGetResource( 0, RT_RCDATA, 1, &sel ), 0 );
        check( "-> its data", _fstrcmp( (char FAR *)MAKEP( sel, 0 ), "hello" ), 0 );
        check( "DosGetResource of no resource", DosGetResource( 0, RT_RCDATA, 2, &sel ), ERROR_INVALID_PARAMETER );
        check( "DosQAppType", DosQAppType( argv[0], &type ), 0 );
    }

    {
        PFNSIGHANDLER prev;
        USHORT        prev_action;
        int           i;

        check( "DosSetSigHandler (flag A)", DosSetSigHandler( flag_handler, &prev, &prev_action, SIGA_ACCEPT, SIG_PFLG_A ), 0 );
        check( "-> the default before", prev_action, SIGA_KILL );
        check( "DosFlagProcess", DosFlagProcess( pi.pid, 0, 0, 42 ), 0 );
        for( i = 0; i < 100 && !flag_num; i++ ) DosSleep( 10L );
        check( "-> the handler ran", flag_num, SIG_PFLG_A );
        check( "-> with the flag's argument", flag_arg, 42 );
        check( "SIGA_ACKNOWLEDGE", DosSetSigHandler( NULL, NULL, NULL, SIGA_ACKNOWLEDGE, SIG_PFLG_A ), 0 );
        flag_num = 0;
        check( "DosHoldSignal (hold)", DosHoldSignal( HLDSIG_DISABLE ), 0 );
        DosFlagProcess( pi.pid, 0, 0, 7 );
        DosSleep( 50L );
        check( "-> held", flag_num, 0 );
        check( "DosHoldSignal (release)", DosHoldSignal( HLDSIG_ENABLE ), 0 );
        for( i = 0; i < 100 && !flag_num; i++ ) DosSleep( 10L );
        check( "-> delivered then", flag_arg, 7 );
        DosSetSigHandler( NULL, NULL, NULL, SIGA_ACKNOWLEDGE, SIG_PFLG_A );
        check( "DosSetSigHandler (Ctrl+C)", DosSetSigHandler( ctrlc_handler, &prev, &prev_action, SIGA_ACCEPT, SIG_CTRLC ), 0 );
        check( "DosSendSignal (Ctrl+C to itself)", DosSendSignal( pi.pid, SIG_CTRLC ), 0 );
        for( i = 0; i < 100 && !ctrlc_num; i++ ) DosSleep( 10L );
        check( "-> its handler ran, not the end", ctrlc_num, SIG_CTRLC );
        check( "DosExitList (add 1)", DosExitList( EXLST_ADD, exit_first ), 0 );
        check( "DosExitList (add 2)", DosExitList( EXLST_ADD, exit_second ), 0 );
    }

    {
        HFILE       hf, hdup = 0xFFFF, hr, hw;
        USHORT      action, state, verify, wrote, got;
        FILESTATUS  fs;
        FSALLOCATE  fsa;
        FILELOCK    lock, none;
        char        buf[260];
        PSZ         value;

        check( "DosOpen (C:\\NEDT.TMP)", DosOpen( "C:\\NEDT.TMP", &hf, &action, 0L, 0, 0x12, 0x42, 0L ), 0 );
        DosWrite( hf, "0123456789", 10, &wrote );
        check( "DosDupHandle", DosDupHandle( hf, &hdup ), 0 );
        check( "-> a new handle", hdup != hf && hdup != 0xFFFF, 1 );
        check( "DosQFHandState", DosQFHandState( hdup, &state ), 0 );
        check( "DosBufReset", DosBufReset( hf ), 0 );
        lock.lOffset = 0; lock.lRange = 4; none.lOffset = 0; none.lRange = 0;
        check( "DosFileLocks (lock)", DosFileLocks( hf, (PLONG)&none, (PLONG)&lock ), 0 );
        check( "DosFileLocks (unlock)", DosFileLocks( hf, (PLONG)&lock, (PLONG)&none ), 0 );
        DosClose( hdup );
        DosClose( hf );
        check( "DosQPathInfo (level 1)", DosQPathInfo( "C:\\NEDT.TMP", 1, (PBYTE)&fs, sizeof( fs ), 0L ), 0 );
        check( "-> its size", fs.cbFile, 10 );
        check( "DosQPathInfo (full name)", DosQPathInfo( "nedt.tmp", 5, (PBYTE)buf, sizeof( buf ), 0L ), 0 );
        check( "-> C:\\NEDT.TMP", stricmp( buf, "C:\\NEDT.TMP" ), 0 );
        check( "DosSetFileMode (read-only)", DosSetFileMode( "C:\\NEDT.TMP", FILE_READONLY, 0L ), 0 );
        DosQPathInfo( "C:\\NEDT.TMP", 1, (PBYTE)&fs, sizeof( fs ), 0L );
        check( "-> read-only", fs.attrFile & FILE_READONLY, FILE_READONLY );
        fs.attrFile = FILE_NORMAL;
        check( "DosSetPathInfo (normal again)", DosSetPathInfo( "C:\\NEDT.TMP", 1, (PBYTE)&fs, sizeof( fs ), 0, 0L ), 0 );
        check( "DosCopy", DosCopy( "C:\\NEDT.TMP", "C:\\NEDT2.TMP", 0, 0L ), 0 );
        check( "DosEditName", DosEditName( 1, "NEDT2.TMP", "*.BAK", (PBYTE)buf, sizeof( buf ) ), 0 );
        check( "-> NEDT2.BAK", strcmp( buf, "NEDT2.BAK" ), 0 );
        check( "DosSearchPath", DosSearchPath( 0, "C:\\", "NEDT2.TMP", (PBYTE)buf, sizeof( buf ) ), 0 );
        check( "-> found on C:", strcmp( buf, "C:\\NEDT2.TMP" ), 0 );
        DosDelete( "C:\\NEDT.TMP", 0L );
        DosDelete( "C:\\NEDT2.TMP", 0L );
        check( "DosMakePipe", DosMakePipe( &hr, &hw, 512 ), 0 );
        DosWrite( hw, "pipe", 4, &wrote );
        check( "-> what was written comes out", DosRead( hr, buf, 4, &got ) == 0 && got == 4 && memcmp( buf, "pipe", 4 ) == 0, 1 );
        DosClose( hr ); DosClose( hw );
        check( "DosQVerify", DosQVerify( &verify ), 0 );
        check( "DosQFSInfo (allocation)", DosQFSInfo( 3, 1, (PBYTE)&fsa, sizeof( fsa ) ), 0 );
        check( "-> sectors of some bytes", fsa.cbSector > 0, 1 );
        check( "DosScanEnv", DosScanEnv( "PATH", &value ), 0 );
        check( "-> a value", value != NULL, 1 );
    }

    {
        /* 1.x EA lists (ne_ea16.rs): FEALIST { cbList; FEA { fEA, cbName,
           cbValue }, name, NUL, value }, GEALIST { cbList; cbName, name, NUL }. */
        static BYTE fea[] = { 15, 0, 0, 0,  0, 3, 3, 0,  'K', 'E', 'Y', 0,  'a', 'b', 'c' };
        static BYTE gea[] = { 9, 0, 0, 0,  3, 'K', 'E', 'Y', 0 };
        BYTE        answer[64], dena[64];
        EAOP        eaop;
        HFILE       hf;
        HDIR        hdir = HDIR_CREATE;
        USHORT      action, count = 1;
        ULONG       n = 1;
        FILEFINDBUF2 ffb;

        eaop.fpGEAList = NULL; eaop.fpFEAList = (PFEALIST)fea; eaop.oError = 0;
        check( "DosOpen2 (with an EA)", DosOpen2( "C:\\NEEA.TMP", &hf, &action, 0L, 0, 0x12, 0x42, &eaop, 0L ), 0 );
        DosClose( hf );
        *(ULONG *)answer = sizeof( answer );
        eaop.fpGEAList = (PGEALIST)gea; eaop.fpFEAList = (PFEALIST)answer;
        check( "DosQPathInfo (level 3, the EA)", DosQPathInfo( "C:\\NEEA.TMP", 3, (PBYTE)&eaop, sizeof( eaop ), 0L ), 0 );
        check( "-> its value", answer[4 + 2] == 3 && memcmp( answer + 4 + 4 + 4, "abc", 3 ) == 0, 1 );
        check( "DosEnumAttribute", DosEnumAttribute( 1, "C:\\NEEA.TMP", 1L, dena, sizeof( dena ), &n, 1L, 0L ), 0 );
        check( "-> one DENA1: KEY", n == 1 && dena[1] == 3 && memcmp( dena + 4, "KEY", 3 ) == 0, 1 );
        check( "DosFindFirst2 (level 2)", DosFindFirst2( "C:\\NEEA.TMP", &hdir, 0, &ffb, sizeof( ffb ), &count, 2, 0L ), 0 );
        check( "-> the EA size", ffb.cbList > 4, 1 );
        DosFindClose( hdir );
        eaop.fpGEAList = NULL; eaop.fpFEAList = (PFEALIST)fea;
        check( "DosMkDir2 (with an EA)", DosMkDir2( "C:\\NEEADIR", &eaop, 0L ), 0 );
        DosRmDir( "C:\\NEEADIR", 0L );
        DosDelete( "C:\\NEEA.TMP", 0L );
    }

    {
        /* ne_misc16.rs: asynchronous I/O, suballocation, DosFileIO, devices. */
        static ULONG iosem;
        static BYTE  cmds[] = {
            2, 0,  0, 0,  0, 0, 0, 0,  0, 0, 0, 0,           /* FIO_SEEK to 0 (begin) */
            4, 0,  0, 0, 0, 0,  5, 0,  0, 0,                 /* FIO_WRITE: buffer set below, 5 bytes */
            2, 0,  0, 0,  0, 0, 0, 0,  0, 0, 0, 0,           /* FIO_SEEK to 0 */
            3, 0,  0, 0, 0, 0,  5, 0,  0, 0                  /* FIO_READ: buffer set below */
        };
        HFILE       hf;
        USHORT      action, err = 0xFFFF, count = 0, off1, off2, cbq;
        SEL         sel;
        LONG        bad = -1;
        BYTE        info, qbuf[64];
        USHORT      disks = 9;
        PFN         prev;
        char        rbuf[8];

        DosOpen( "C:\\NEIO.TMP", &hf, &action, 0L, 0, 0x12, 0x42, 0L );
        iosem = 1;
        check( "DosWriteAsync", DosWriteAsync( hf, &iosem, &err, "async", 5, &count ), 0 );
        check( "-> done, the semaphore clear", DosSemWait( &iosem, 2000L ) == 0 && err == 0 && count == 5, 1 );
        *(char FAR * FAR *)(cmds + 14) = "fileio";
        *(char FAR * FAR *)(cmds + 36) = rbuf;
        check( "DosFileIO (seek, write, seek, read)", DosFileIO( hf, cmds, sizeof( cmds ), &bad ), 0 );
        check( "-> wrote and read back", memcmp( rbuf, "filei", 5 ) == 0 && *(USHORT *)(cmds + 42) == 5, 1 );
        DosChgFilePtr( hf, 0L, 0, (PULONG)&bad );
        iosem = 1;
        check( "DosReadAsync", DosReadAsync( hf, &iosem, &err, rbuf, 5, &count ), 0 );
        check( "-> done", DosSemWait( &iosem, 2000L ) == 0 && count == 5, 1 );
        DosClose( hf );
        DosDelete( "C:\\NEIO.TMP", 0L );

        DosAllocSeg( 4096, &sel, 0 );
        check( "DosSubSet", DosSubSet( sel, 1, 4096 ), 0 );
        check( "DosSubAlloc", DosSubAlloc( sel, &off1, 64 ), 0 );
        check( "DosSubAlloc (another)", DosSubAlloc( sel, &off2, 64 ), 0 );
        check( "-> two blocks", off1 != off2, 1 );
        check( "DosSubFree", DosSubFree( sel, off1, 64 ), 0 );
        DosFreeSeg( sel );

        check( "DosDevConfig (printers)", DosDevConfig( &info, 0, 0 ), 0 );
        cbq = sizeof( qbuf );
        check( "DosQFSAttach (C:)", DosQFSAttach( "C:", 0, 1, qbuf, &cbq, 0L ), 0 );
        check( "-> the name C:", qbuf[4] == 'C' && qbuf[5] == ':', 1 );
        check( "DosPhysicalDisk (count)", DosPhysicalDisk( 1, (PBYTE)&disks, 2, NULL, 0 ), 0 );
        check( "-> no disks of its own", disks, 0 );
        check( "DosSetVec", DosSetVec( 0, (PFN)thread_returns, &prev ), 0 );
        check( "DosR2StackRealloc", DosR2StackRealloc( 512 ), 0 );
    }

    {
        /* ne_que16.rs: a queue, the NLS calls, the code page. */
        HQUEUE      hq, hq2;
        QUEUERESULT qr;
        USHORT      cb, n, owner, len;
        ULONG       data;
        BYTE        pri;
        COUNTRYCODE cc;
        COUNTRYINFO ci;
        char        text[4];
        USHORT      cps[2], cplen;
        BYTE        collate[256];

        check( "DosCreateQueue", DosCreateQueue( &hq, 0, "\\QUEUES\\NEDT" ), 0 );
        check( "DosOpenQueue", DosOpenQueue( &owner, &hq2, "\\QUEUES\\NEDT" ), 0 );
        check( "DosWriteQueue", DosWriteQueue( hq2, 77, 6, "hello", 0 ), 0 );
        check( "DosQueryQueue", DosQueryQueue( hq, &n ) == 0 && n == 1, 1 );
        check( "DosReadQueue", DosReadQueue( hq, (PULONG)&qr, &cb, &data, 0, 0, &pri, 0L ), 0 );
        check( "-> the element in a segment", cb == 6 && _fstrcmp( (char FAR *)data, "hello" ) == 0, 1 );
        check( "-> its event code", qr.usEventCode, 77 );
        DosFreeSeg( (SEL)(data >> 16) );
        check( "DosCloseQueue", DosCloseQueue( hq ), 0 );

        cc.country = 0; cc.codepage = 0;
        check( "DosGetCtryInfo", DosGetCtryInfo( sizeof( ci ), &cc, &ci, &len ), 0 );
        check( "-> 38 bytes with a country", len == 38 && ci.country != 0, 1 );
        strcpy( text, "abc" );
        check( "DosCaseMap", DosCaseMap( 3, &cc, text ), 0 );
        check( "-> ABC", strcmp( text, "ABC" ), 0 );
        check( "DosGetCollate", DosGetCollate( sizeof( collate ), &cc, (PCHAR)collate, &len ), 0 );
        check( "DosSetProcCp (850)", DosSetProcCp( 850, 0 ), 0 );
        check( "-> DosGetCp says 850", DosGetCp( sizeof( cps ), cps, &cplen ) == 0 && cps[0] == 850, 1 );
    }

    {
        /* ne_shell16.rs: profiles and the switch list (no PM window needed). */
        char     value[32];
        ULONG    size, n;
        HINI     hini;
        USHORT   wsize;
        SWCNTRL  swc;
        HSWITCH  hsw;

        check( "PrfWriteProfileString", PrfWriteProfileString( HINI_USERPROFILE, "NEDT", "key", "value" ), TRUE );
        check( "PrfQueryProfileString", (int)PrfQueryProfileString( HINI_USERPROFILE, "NEDT", "key", "none", value, sizeof( value ) ), 6 );
        check( "-> the value", strcmp( value, "value" ), 0 );
        check( "PrfQueryProfileSize", PrfQueryProfileSize( HINI_USERPROFILE, "NEDT", "key", &size ) == TRUE && size == 6, 1 );
        check( "WinQueryProfileString (OS2.INI)", WinQueryProfileString( 0, "NEDT", "key", "none", value, sizeof( value ) ), 6 );
        PrfWriteProfileString( HINI_USERPROFILE, "NEDT", "num", "42" );
        check( "PrfQueryProfileInt", PrfQueryProfileInt( HINI_USERPROFILE, "NEDT", "num", 0 ), 42 );
        PrfWriteProfileString( HINI_USERPROFILE, "NEDT", NULL, NULL );
        hini = PrfOpenProfile( 0, "C:\\NEDT.INI" );
        check( "PrfOpenProfile (a 32-bit handle in DX:AX)", hini != 0, 1 );
        check( "PrfWriteProfileData", PrfWriteProfileData( hini, "app", "data", "\x01\x02\x03", 3 ), TRUE );
        n = sizeof( value );
        check( "PrfQueryProfileData", PrfQueryProfileData( hini, "app", "data", value, &n ) == TRUE && n == 3 && value[2] == 3, 1 );
        check( "PrfCloseProfile", PrfCloseProfile( hini ), TRUE );
        DosDelete( "C:\\NEDT.INI", 0L );
        wsize = 0;
        check( "WinQueryProfileSize (none)", WinQueryProfileSize( 0, "NEDT", "gone", &wsize ) == FALSE, 1 );

        memset( &swc, 0, sizeof( swc ) );
        swc.idProcess = pi.pid;
        strcpy( swc.szSwtitle, "NE DOS test" );
        hsw = WinAddSwitchEntry( &swc );
        check( "WinAddSwitchEntry", hsw != 0, 1 );
        memset( &swc, 0, sizeof( swc ) );
        check( "WinQuerySwitchEntry", WinQuerySwitchEntry( hsw, &swc ), 0 );
        check( "-> its title", strcmp( swc.szSwtitle, "NE DOS test" ), 0 );
        check( "WinQuerySwitchList (the count)", WinQuerySwitchList( 0, NULL, 0 ) >= 1, 1 );
        check( "WinRemoveSwitchEntry", WinRemoveSwitchEntry( hsw ), 0 );
    }

    {
        /* DosFlagProcess to another process (through the host). */
        HSEM ready;
        check( "DosCreateSem (the flagged child's)", DosCreateSem( CSEM_PUBLIC, &ready, FLAG_SEM ), 0 );
        DosSemSet( ready );
        exec_args( args, argv[0], "flagged" );
        check( "DosExecPgm (a child to flag)", DosExecPgm( fail, sizeof( fail ), EXEC_ASYNCRESULT, args, NULL, &res, argv[0] ), 0 );
        child = res.codeTerminate;
        check( "-> it set its flag handler", DosSemWait( ready, 10000L ), 0 );
        check( "DosFlagProcess (another process)", DosFlagProcess( child, FLGP_PID, PFLG_B, FLAG_ARG ), 0 );
        check( "-> DosCwait", DosCwait( DCWA_PROCESS, DCWW_WAIT, &res, &got, child ), 0 );
        check( "-> its handler had the flag's argument", res.codeResult, FLAG_ARG );
        DosCloseSem( ready );
        check( "DosFlagProcess (no such process)", DosFlagProcess( 30000, FLGP_PID, PFLG_A, 1 ), ERROR_INVALID_PROCID );
    }

    exec_args( args, argv[0], "child 7" );
    check( "DosExecPgm (synchronous)", DosExecPgm( fail, sizeof( fail ), EXEC_SYNC, args, NULL, &res, argv[0] ), 0 );
    check( "-> the child's exit code", res.codeResult, 7 );
    check( "-> it ended normally", res.codeTerminate, TC_EXIT );

    exec_args( args, argv[0], "child 9" );
    check( "DosExecPgm (asynchronous)", DosExecPgm( fail, sizeof( fail ), EXEC_ASYNCRESULT, args, NULL, &res, argv[0] ), 0 );
    child = res.codeTerminate;      /* the child's PID */
    check( "DosCwait", DosCwait( DCWA_PROCESS, DCWW_WAIT, &res, &got, child ), 0 );
    check( "-> that child", got, child );
    check( "-> its exit code", res.codeResult, 9 );

    exec_args( args, argv[0], "wait" );
    DosExecPgm( fail, sizeof( fail ), EXEC_ASYNCRESULT, args, NULL, &res, argv[0] );
    child = res.codeTerminate;
    check( "DosKillProcess", DosKillProcess( DKP_PROCESS, child ), 0 );
    check( "-> DosCwait sees it end", DosCwait( DCWA_PROCESS, DCWW_WAIT, &res, &got, child ), 0 );
    check( "-> killed", res.codeTerminate, TC_KILLPROCESS );

    printf( "ne_dos_test: done %d/%d\n", checks - failures, checks );
    return failures;
}
