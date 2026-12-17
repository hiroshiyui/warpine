/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * kbd_relay_test.c — a child's keyboard input from its parent's window
 * (ADR-0014 addendum, Warpine's own).
 *
 * Run in a window (the integration test drives it with a GUI script), it
 * starts the built-in CMD.EXE with EXEC_SYNC: a child process of its own,
 * which gets the window's keys while it runs. The test types
 *     echo relayed> C:\RELAY.TXT   Enter
 *     exit                          Enter
 * into it, then z, which this program must read itself once the child
 * ended. Then the same with EXEC_ASYNCRESULT, a child not waited for by
 * the call (round four): it gets the window's keys too while it runs,
 *     echo async> C:\ASYNC.TXT     Enter
 *     exit                          Enter
 * and this program, waiting for it with DosWaitChild, reads y after it.
 * In the first CMD.EXE the test also runs a pipeline of this program
 * copied to C:\KRT.EXE (round five: a pipeline's first program reads the
 * window's keys too, while it feeds the next):
 *     C:\KRT.EXE line | C:\KRT.EXE copy > C:\PIPE.TXT   Enter
 *     piped                                              Enter
 * "line" reads one line from its standard input and writes it out;
 * "copy" copies its input to its output.
 * Last (round nine C4), DosExecPgm's own redirection: this program puts
 * C:\DATA.TXT on its handle 0 (DosDupHandle) and starts C:\KRT.EXE
 * "beside" with EXEC_SYNC, which reads a line of that file from handle 0
 * and the key w from the window beside it, and writes both to
 * C:\BESIDE.TXT.
 * It then checks both files and paints the bottom row green (all well) or
 * red, for the test to see, and waits for the window to close.
 */

#define INCL_DOS
#define INCL_VIO
#define INCL_KBD
#include <os2.h>
#include <string.h>

#define ROWS        25
#define GREEN_BAR   0x2F
#define RED_BAR     0x4F

static void say( const char *s )
{
    VioWrtTTY( (PCH)s, strlen( s ), 0 );
}

/* The first word of this program's arguments (pib_pchcmd: its name, then
 * its arguments), or "". */
static const char *first_arg( void )
{
    PTIB ptib;
    PPIB ppib;
    const char *p;
    DosGetInfoBlocks( &ptib, &ppib );
    p = ppib->pib_pchcmd;
    if( !p ) return "";
    p += strlen( p ) + 1;
    while( *p == ' ' ) p++;
    return p;
}

/* Whether the file `name` starts with `text`. */
static int file_starts( const char *name, const char *text )
{
    char buf[32];
    HFILE hf;
    ULONG action, got = 0;
    memset( buf, 0, sizeof( buf ) );
    if( DosOpen( (PSZ)name, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_FAIL_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                 OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL ) != 0 ) return 0;
    DosRead( hf, buf, sizeof( buf ) - 1, &got );
    DosClose( hf );
    return strncmp( buf, text, strlen( text ) ) == 0;
}

/* "beside": a line of standard input (a file) and a key from the window
 * (KbdCharIn), written to C:\BESIDE.TXT as "<line>:<key>". */
static int beside_mode( void )
{
    char buf[64];
    ULONG got, put, action, n = 0;
    KBDKEYINFO key;
    HFILE hf;
    while( n < sizeof( buf ) - 3 && DosRead( 0, buf + n, 1, &got ) == 0 && got == 1 ) {
        if( buf[n] == '\n' || buf[n] == '\r' ) break;
        n++;
    }
    memset( &key, 0, sizeof( key ) );
    if( KbdCharIn( &key, IO_WAIT, 0 ) != 0 ) return 1;
    buf[n++] = ':';
    buf[n++] = key.chChar;
    if( DosOpen( (PSZ)"C:\\BESIDE.TXT", &hf, &action, 0, FILE_NORMAL,
                 OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                 OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL ) != 0 ) return 1;
    DosWrite( hf, buf, n, &put );
    DosClose( hf );
    return 0;
}

/* The window's keys beside a file on handle 0, for a child DosExecPgm
 * starts (`ChildStdio::Host`). */
static int keys_beside_a_file( void )
{
    static char args[] = "C:\\KRT.EXE\0beside\0";
    char fail[64];
    RESULTCODES res;
    HFILE hf, saved = (HFILE)-1, zero = 0;
    ULONG action, put;
    int ok = 1;
    if( DosOpen( (PSZ)"C:\\DATA.TXT", &hf, &action, 0, FILE_NORMAL,
                 OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                 OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL ) != 0 ) return 0;
    DosWrite( hf, "filedata\r\n", 10, &put );
    DosClose( hf );
    if( DosOpen( (PSZ)"C:\\DATA.TXT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_FAIL_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                 OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL ) != 0 ) return 0;
    if( DosDupHandle( 0, &saved ) != 0 || DosDupHandle( hf, &zero ) != 0 ) ok = 0;
    DosClose( hf );
    say( "kbd_relay_test: a child reads C:\\DATA.TXT and a key; press w\r\n" );
    if( ok && DosExecPgm( fail, sizeof( fail ), EXEC_SYNC, (PSZ)args, NULL, &res, (PSZ)"C:\\KRT.EXE" ) != 0 ) ok = 0;
    zero = 0;
    if( saved != (HFILE)-1 ) {
        DosDupHandle( saved, &zero );
        DosClose( saved );
    }
    return ok && file_starts( "C:\\BESIDE.TXT", "filedata:w" );
}

/* "line": one line of standard input (the window's keys) to the output;
 * "copy": standard input to the output until it ends. */
static int child_mode( const char *mode )
{
    char buf[128];
    ULONG got, put, n = 0;
    if( strncmp( mode, "line", 4 ) == 0 ) {
        while( n < sizeof( buf ) && DosRead( 0, buf + n, 1, &got ) == 0 && got == 1 ) {
            if( buf[n] == '\n' || buf[n] == '\r' ) break;
            n++;
        }
        DosWrite( 1, buf, n, &put );
        DosWrite( 1, "\r\n", 2, &put );
        return 0;
    }
    while( DosRead( 0, buf, sizeof( buf ), &got ) == 0 && got > 0 ) DosWrite( 1, buf, got, &put );
    return 0;
}

int main( void )
{
    static char args[] = "CMD.EXE\0/K\0";
    const char *mode = first_arg();
    char fail[64];
    RESULTCODES res;
    APIRET rc;
    HFILE hf;
    ULONG action, got;
    char text[32];
    KBDKEYINFO key;
    PID ended;
    BYTE attr;
    int ok = 1;

    if( strncmp( mode, "line", 4 ) == 0 || strncmp( mode, "copy", 4 ) == 0 ) return child_mode( mode );
    if( strncmp( mode, "beside", 6 ) == 0 ) return beside_mode();

    say( "kbd_relay_test: starting CMD.EXE\r\n" );
    rc = DosExecPgm( fail, sizeof( fail ), EXEC_SYNC, (PSZ)args, NULL, &res, (PSZ)"CMD.EXE" );
    if( rc != 0 ) ok = 0;

    /* What was typed into the child reached it. */
    memset( text, 0, sizeof( text ) );
    if( DosOpen( (PSZ)"C:\\RELAY.TXT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_FAIL_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                 OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL ) == 0 ) {
        DosRead( hf, text, sizeof( text ) - 1, &got );
        DosClose( hf );
    }
    if( strncmp( text, "relayed", 7 ) != 0 ) ok = 0;
    /* The pipeline's first program read the window's keys. */
    memset( text, 0, sizeof( text ) );
    if( DosOpen( (PSZ)"C:\\PIPE.TXT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_FAIL_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                 OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL ) == 0 ) {
        DosRead( hf, text, sizeof( text ) - 1, &got );
        DosClose( hf );
    }
    if( strncmp( text, "piped", 5 ) != 0 ) ok = 0;

    /* The window's keys are this program's again. */
    say( "kbd_relay_test: the child ended; press z\r\n" );
    memset( &key, 0, sizeof( key ) );
    if( KbdCharIn( &key, IO_WAIT, 0 ) != 0 || key.chChar != 'z' ) ok = 0;

    /* A child not waited for by DosExecPgm gets the keys while it runs. */
    say( "kbd_relay_test: starting CMD.EXE (EXEC_ASYNCRESULT)\r\n" );
    rc = DosExecPgm( fail, sizeof( fail ), EXEC_ASYNCRESULT, (PSZ)args, NULL, &res, (PSZ)"CMD.EXE" );
    if( rc != 0 ) ok = 0;
    else if( DosWaitChild( DCWA_PROCESS, DCWW_WAIT, &res, &ended, res.codeTerminate ) != 0 ) ok = 0;
    memset( text, 0, sizeof( text ) );
    if( DosOpen( (PSZ)"C:\\ASYNC.TXT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_FAIL_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                 OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL ) == 0 ) {
        DosRead( hf, text, sizeof( text ) - 1, &got );
        DosClose( hf );
    }
    if( strncmp( text, "async", 5 ) != 0 ) ok = 0;
    say( "kbd_relay_test: the second child ended; press y\r\n" );
    memset( &key, 0, sizeof( key ) );
    if( KbdCharIn( &key, IO_WAIT, 0 ) != 0 || key.chChar != 'y' ) ok = 0;

    if( !keys_beside_a_file() ) ok = 0;

    say( ok ? "kbd_relay_test: ok\r\n" : "kbd_relay_test: FAIL\r\n" );
    attr = ok ? GREEN_BAR : RED_BAR;
    VioWrtNAttr( &attr, 80, ROWS - 1, 0, 0 );

    /* Until the window closes. */
    KbdCharIn( &key, IO_WAIT, 0 );
    return ok ? 0 : 1;
}
