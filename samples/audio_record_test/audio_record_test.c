/*
 * audio_record_test.c - MCI_RECORD and MCI_SAVE (round nine C3).
 *
 * Run with WARPINE_AUDIO_SOURCE naming a WAV file, Warpine records from it
 * in place of a device, in real time. This program opens an empty
 * waveaudio device (44.1 kHz, 16-bit stereo), records 200 ms into it with
 * MCI_WAIT, records 100 ms over its start (MCI_RECORD_OVERWRITE), saves it
 * as rec.wav (MCI_SAVE_FILE) and opens rec.wav again; then records through
 * the string commands until "stop" and saves that too. The test's source
 * holds samples of SOURCE_LEVEL alone: every saved sample, on both
 * channels, is that.
 *
 * With the argument "none" (and no source) it checks that recording is
 * refused: capability "can record" is FALSE, MCI_RECORD unsupported.
 *
 * Each check prints "audio_record_test: <name>: ok" or ": FAIL", then
 * "audio_record_test: done <passed>/<total>".
 */
#define INCL_DOS
#define INCL_DOSPROCESS
#define INCL_OS2MM
#include <os2.h>
#include <os2me.h>
#include <string.h>

/* The test's source file: 16-bit samples of this value. */
#define SOURCE_LEVEL 1234
#define REC_BYTES    ( 200 * 441 / 10 * 4 )

static int passed, total;

static void write_stdout( const char *s )
{
    ULONG written;
    DosWrite( 1, (PVOID)s, strlen( s ), &written );
}

static void check( const char *name, BOOL ok )
{
    total++;
    write_stdout( "audio_record_test: " );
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

static ULONG send( const char *cmd, char *ret )
{
    ret[ 0 ] = 0;
    return( mciSendString( (PSZ)cmd, ret, 64, 0, 0 ) );
}

static ULONG status_of( USHORT id, ULONG item )
{
    MCI_STATUS_PARMS status;

    memset( &status, 0, sizeof( status ) );
    status.ulItem = item;
    if( mciSendCommand( id, MCI_STATUS, MCI_WAIT | MCI_STATUS_ITEM, &status, 0 ) != MCIERR_SUCCESS )
        return( 0xFFFFFFFF );
    return( status.ulReturn );
}

static USHORT open_device( PSZ element )
{
    MCI_OPEN_PARMS open;
    ULONG          flags = MCI_WAIT | MCI_OPEN_TYPE_ID;

    memset( &open, 0, sizeof( open ) );
    open.pszDeviceType = (PSZ)MAKEULONG( MCI_DEVTYPE_WAVEFORM_AUDIO, 0 );
    if( element != NULL ) {
        open.pszElementName = element;
        flags |= MCI_OPEN_ELEMENT;
    }
    if( mciSendCommand( 0, MCI_OPEN, flags, &open, 0 ) != MCIERR_SUCCESS )
        return( 0 );
    return( open.usDeviceID );
}

static ULONG file_size( PSZ name )
{
    FILESTATUS3 fs;

    if( DosQueryPathInfo( name, FIL_STANDARD, &fs, sizeof( fs ) ) != 0 )
        return( 0 );
    return( fs.cbFile );
}

/* Whether every sample of the 16-bit file `name` is SOURCE_LEVEL. */
static BOOL samples_are_the_sources( PSZ name )
{
    static BYTE file[ 44 + REC_BYTES ];
    HFILE hf;
    ULONG action, got, i;

    if( DosOpen( name, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW,
                 OPEN_ACCESS_READONLY | OPEN_SHARE_DENYWRITE, NULL ) != 0 )
        return( FALSE );
    DosRead( hf, file, sizeof( file ), &got );
    DosClose( hf );
    if( got != sizeof( file ) || memcmp( file, "RIFF", 4 ) != 0 )
        return( FALSE );
    for( i = 44; i < got; i += 2 ) {
        if( (SHORT)( file[ i ] | file[ i + 1 ] << 8 ) != SOURCE_LEVEL )
            return( FALSE );
    }
    return( TRUE );
}

static void refused( void )
{
    MCI_RECORD_PARMS rec;
    char             ret[ 64 ];
    USHORT           id;

    check( "capability can record is FALSE",
           send( "capability waveaudio can record", ret ) == MCIERR_SUCCESS && strcmp( ret, "FALSE" ) == 0 );
    id = open_device( NULL );
    check( "MCI_OPEN", id != 0 );
    memset( &rec, 0, sizeof( rec ) );
    rec.ulTo = 100;
    check( "MCI_RECORD unsupported without a source",
           mciSendCommand( id, MCI_RECORD, MCI_WAIT | MCI_TO, &rec, 0 ) == MCIERR_UNSUPPORTED_FUNCTION );
    mciSendCommand( id, MCI_CLOSE, MCI_WAIT, NULL, 0 );
}

static void records( void )
{
    MCI_RECORD_PARMS rec;
    MCI_SAVE_PARMS   save;
    char             ret[ 64 ];
    USHORT           id, again;
    ULONG            rc;

    check( "capability can record is TRUE",
           send( "capability waveaudio can record", ret ) == MCIERR_SUCCESS && strcmp( ret, "TRUE" ) == 0 );
    id = open_device( NULL );
    check( "MCI_OPEN", id != 0 );

    memset( &rec, 0, sizeof( rec ) );
    rec.ulTo = 200;
    rc = mciSendCommand( id, MCI_RECORD, MCI_WAIT | MCI_TO, &rec, 0 );
    check( "MCI_RECORD 200 ms, waiting", rc == MCIERR_SUCCESS );
    check( "its length is 200 ms", status_of( id, MCI_STATUS_LENGTH ) == 200 );
    check( "stopped after it", status_of( id, MCI_STATUS_MODE ) == MCI_MODE_STOP );

    rec.ulFrom = 0;
    rec.ulTo = 100;
    rc = mciSendCommand( id, MCI_RECORD, MCI_WAIT | MCI_FROM | MCI_TO | MCI_RECORD_OVERWRITE, &rec, 0 );
    check( "MCI_RECORD over its first 100 ms", rc == MCIERR_SUCCESS && status_of( id, MCI_STATUS_LENGTH ) == 200 );
    check( "MCI_RECORD with both INSERT and OVERWRITE refused",
           mciSendCommand( id, MCI_RECORD, MCI_RECORD_INSERT | MCI_RECORD_OVERWRITE, &rec, 0 ) == MCIERR_INVALID_FLAG );

    memset( &save, 0, sizeof( save ) );
    save.pszFileName = "rec.wav";
    rc = mciSendCommand( id, MCI_SAVE, MCI_WAIT | MCI_SAVE_FILE, &save, 0 );
    check( "MCI_SAVE rec.wav", rc == MCIERR_SUCCESS && file_size( "rec.wav" ) == 44 + REC_BYTES );
    check( "its samples are the source's", samples_are_the_sources( "rec.wav" ) );
    mciSendCommand( id, MCI_CLOSE, MCI_WAIT, NULL, 0 );

    again = open_device( "rec.wav" );
    check( "rec.wav opens again, 200 ms long", again != 0 && status_of( again, MCI_STATUS_LENGTH ) == 200 );
    mciSendCommand( again, MCI_CLOSE, MCI_WAIT, NULL, 0 );
    DosDelete( "rec.wav" );

    check( "open waveaudio alias s", send( "open waveaudio alias s wait", ret ) == MCIERR_SUCCESS );
    check( "record s", send( "record s", ret ) == MCIERR_SUCCESS );
    send( "status s mode", ret );
    check( "status s mode is recording", strcmp( ret, "recording" ) == 0 );
    DosSleep( 100 );
    check( "stop s", send( "stop s wait", ret ) == MCIERR_SUCCESS );
    send( "status s mode", ret );
    check( "status s mode is stopped", strcmp( ret, "stopped" ) == 0 );
    send( "status s length", ret );
    check( "status s length is at least 100 ms", ret[ 0 ] != '0' && strlen( ret ) >= 3 );
    check( "save s Str.wav", send( "save s Str.wav wait", ret ) == MCIERR_SUCCESS && file_size( "Str.wav" ) > 44 );
    check( "close s", send( "close s", ret ) == MCIERR_SUCCESS );
    DosDelete( "Str.wav" );
}

int main( int argc, char **argv )
{
    if( argc > 1 && strcmp( argv[ 1 ], "none" ) == 0 )
        refused();
    else
        records();
    write_stdout( "audio_record_test: done " );
    write_num( passed );
    write_stdout( "/" );
    write_num( total );
    write_stdout( "\r\n" );
    return( passed == total ? 0 : 1 );
}
