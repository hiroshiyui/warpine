/*
 * audio_capture_test.c - sound in a headless run (round eight C10).
 *
 * Run with WARPINE_AUDIO_CAPTURE naming a directory, Warpine plays each
 * voice in real time into a WAV file there in place of a device. This
 * program writes a 1 s, 8 kHz, 16-bit stereo file (level.wav) of constant
 * samples (8000 on both channels), plays it without waiting, sets the
 * left channel's level to 50 while it plays (MCI_SET_AUDIO_LEFT), waits
 * for it to end, then beeps (DosBeep 1000 Hz, 100 ms). The test reads the
 * captured files: the left channel halves part way through, the right
 * stays, and the beep lasts 100 ms.
 *
 * Each check prints "audio_capture_test: <name>: ok" or ": FAIL ...",
 * then "audio_capture_test: done <passed>/<total>".
 */
#define INCL_DOS
#define INCL_DOSPROCESS
#define INCL_OS2MM
#include <os2.h>
#include <os2me.h>
#include <string.h>

#define WAV_RATE    8000
#define WAV_MS      1000
#define WAV_FRAMES  ( WAV_RATE * WAV_MS / 1000 )
#define WAV_BYTES   ( WAV_FRAMES * 4 )
#define SET_AT_MS   400
#define SLACK_MS    2000

static int passed, total;

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void check( const char *name, BOOL ok )
{
    total++;
    write_stdout( "audio_capture_test: " );
    write_stdout( name );
    if( ok ) {
        passed++;
        write_stdout( ": ok\r\n" );
    } else {
        write_stdout( ": FAIL\r\n" );
    }
}

static void write_num( int n )
{
    char buf[ 12 ];
    int  i = 11;

    buf[ i ] = 0;
    do { buf[ --i ] = (char)( '0' + n % 10 ); n /= 10; } while( n && i > 0 );
    write_stdout( buf + i );
}

static ULONG now_ms( void )
{
    ULONG ms = 0;
    DosQuerySysInfo( QSV_MS_COUNT, QSV_MS_COUNT, &ms, sizeof( ms ) );
    return ms;
}

static void put_u32( BYTE *p, ULONG v )
{
    p[0] = (BYTE)v; p[1] = (BYTE)( v >> 8 ); p[2] = (BYTE)( v >> 16 ); p[3] = (BYTE)( v >> 24 );
}

static void put_u16( BYTE *p, USHORT v )
{
    p[0] = (BYTE)v; p[1] = (BYTE)( v >> 8 );
}

/* level.wav: RIFF header, 16-byte fmt chunk, 16-bit stereo samples of 8000. */
static BOOL write_wav( void )
{
    static BYTE file[ 44 + WAV_BYTES ];
    HFILE hf;
    ULONG action, written, i;
    APIRET rc;

    memcpy( file, "RIFF", 4 );           put_u32( file + 4, 36 + WAV_BYTES );
    memcpy( file + 8, "WAVEfmt ", 8 );   put_u32( file + 16, 16 );
    put_u16( file + 20, 1 );             put_u16( file + 22, 2 );
    put_u32( file + 24, WAV_RATE );      put_u32( file + 28, WAV_RATE * 4 );
    put_u16( file + 32, 4 );             put_u16( file + 34, 16 );
    memcpy( file + 36, "data", 4 );      put_u32( file + 40, WAV_BYTES );
    for( i = 0; i < WAV_FRAMES * 2; i++ )
        put_u16( file + 44 + i * 2, 8000 );
    rc = DosOpen( "level.wav", &hf, &action, 0, FILE_NORMAL,
                  OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                  OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYWRITE, NULL );
    if( rc != 0 ) return( FALSE );
    rc = DosWrite( hf, file, sizeof( file ), &written );
    DosClose( hf );
    return( rc == 0 && written == sizeof( file ) );
}

int main( void )
{
    MCI_OPEN_PARMS   open;
    MCI_PLAY_PARMS   play;
    MCI_SET_PARMS    set;
    MCI_STATUS_PARMS status;
    ULONG            rc, t, elapsed;

    check( "write level.wav", write_wav() );
    memset( &open, 0, sizeof( open ) );
    open.pszDeviceType  = (PSZ)MAKEULONG( MCI_DEVTYPE_WAVEFORM_AUDIO, 0 );
    open.pszElementName = "level.wav";
    rc = mciSendCommand( 0, MCI_OPEN, MCI_WAIT | MCI_OPEN_TYPE_ID | MCI_OPEN_ELEMENT, &open, 0 );
    check( "MCI_OPEN", rc == MCIERR_SUCCESS );

    memset( &play, 0, sizeof( play ) );
    t = now_ms();
    rc = mciSendCommand( open.usDeviceID, MCI_PLAY, 0, &play, 0 );
    check( "MCI_PLAY without waiting", rc == MCIERR_SUCCESS && now_ms() - t < WAV_MS / 2 );
    memset( &status, 0, sizeof( status ) );
    status.ulItem = MCI_STATUS_MODE;
    rc = mciSendCommand( open.usDeviceID, MCI_STATUS, MCI_WAIT | MCI_STATUS_ITEM, &status, 0 );
    check( "playing: a voice is captured", rc == MCIERR_SUCCESS && status.ulReturn == MCI_MODE_PLAY );

    DosSleep( SET_AT_MS );
    memset( &set, 0, sizeof( set ) );
    set.ulAudio = MCI_SET_AUDIO_LEFT;
    set.ulLevel = 50;
    rc = mciSendCommand( open.usDeviceID, MCI_SET, MCI_WAIT | MCI_SET_AUDIO | MCI_SET_VOLUME, &set, 0 );
    check( "MCI_SET the left level while it plays", rc == MCIERR_SUCCESS );

    /* It plays in real time: it ends after about its length. */
    do {
        DosSleep( 20 );
        status.ulItem = MCI_STATUS_MODE;
        mciSendCommand( open.usDeviceID, MCI_STATUS, MCI_WAIT | MCI_STATUS_ITEM, &status, 0 );
        elapsed = now_ms() - t;
    } while( status.ulReturn == MCI_MODE_PLAY && elapsed < WAV_MS + SLACK_MS );
    check( "it ends after its length", elapsed + 50 >= WAV_MS && elapsed < WAV_MS + SLACK_MS );
    check( "MCI_CLOSE", mciSendCommand( open.usDeviceID, MCI_CLOSE, MCI_WAIT, NULL, 0 ) == MCIERR_SUCCESS );

    t = now_ms();
    check( "DosBeep", DosBeep( 1000, 100 ) == 0 );
    check( "DosBeep lasts its length", now_ms() - t + 20 >= 100 );
    DosDelete( "level.wav" );

    write_stdout( "audio_capture_test: done " );
    write_num( passed );
    write_stdout( "/" );
    write_num( total );
    write_stdout( "\r\n" );
    return( passed == total ? 0 : 1 );
}
