/* SPDX-License-Identifier: GPL-3.0-or-later
 * wrpime.c - what an input method engine says and hears (ADR-0215,
 * <wrpime.h>). The messages are src/input/proto.rs's; the same in Rust is
 * crates/warpine-os2/src/ime_wire.rs. */
#define INCL_DOS
#define INCL_ERRORS
#include <wrpime.h>
#include <string.h>

enum { HELLO = 1, FOCUS = 2, KEY = 3, ANSWER = 4, CHOOSE = 9 };
enum { VERSION = 4 };
/* The longest message Warpine takes, and longer than any request. */
enum { MAX_MESSAGE = 64 * 1024, MAX_REQUEST = 64 };
/* A message's length goes before it. */
enum { LENGTH = 4 };

static unsigned char message[LENGTH + MAX_MESSAGE];
static ULONG used;

/* The code points of UTF-8 text psz, or -1 past `most` of them, for a
 * control character, or where it is no UTF-8. */
static long characters(const char *psz, long most)
{
    const unsigned char *p = (const unsigned char *)( psz ? psz : "" );
    long n = 0;
    while( *p ) {
        /* The bytes that follow the first, and the least such a length is for. */
        unsigned long c = *p++, least = 0;
        int more = 0;
        if( c >= 0xF0 && c < 0xF8 ) { more = 3; c &= 7; least = 0x10000; }
        else if( c >= 0xE0 && c < 0xF0 ) { more = 2; c &= 15; least = 0x800; }
        else if( c >= 0xC0 && c < 0xE0 ) { more = 1; c &= 31; least = 0x80; }
        else if( c >= 0x80 ) return( -1 );
        for( ; more; more-- ) {
            if( ( *p & 0xC0 ) != 0x80 ) return( -1 );
            c = c << 6 | ( *p++ & 0x3F );
        }
        if( c < least || c > 0x10FFFF || ( c >= 0xD800 && c < 0xE000 ) ) return( -1 );
        if( c < 0x20 || ( c >= 0x7F && c < 0xA0 ) || ++n > most ) return( -1 );
    }
    return( n );
}

PCSZ WrpImeCheck(const WRPIMEANSWER *a)
{
    long composed = characters( a->pszComposition, WRPIME_MAX_COMPOSITION );
    ULONG i, covered = 0;
    if( characters( a->pszCommit, WRPIME_MAX_COMMIT ) < 0 ) return( (PCSZ)"the committed text is too long, no UTF-8, or has a control character" );
    if( composed < 0 ) return( (PCSZ)"the composition is too long, no UTF-8, or has a control character" );
    if( a->ulCursor > (ULONG)composed ) return( (PCSZ)"the cursor is past the composition" );
    if( a->cSegments > WRPIME_MAX_SEGMENTS || ( a->cSegments && !a->paSegments ) ) return( (PCSZ)"the segments are too many, or missing" );
    for( i = 0; i < a->cSegments; i++ ) {
        if( !a->paSegments[i].cch || a->paSegments[i].usKind > WRPIME_SELECTED ) return( (PCSZ)"a segment is empty or of no known kind" );
        covered += a->paSegments[i].cch;
    }
    if( a->cSegments && covered != (ULONG)composed ) return( (PCSZ)"the segments do not cover the composition" );
    if( a->cCandidates > WRPIME_MAX_CANDIDATES || ( a->cCandidates && !a->papszCandidates ) ) return( (PCSZ)"the candidates are too many, or missing" );
    for( i = 0; i < a->cCandidates; i++ )
        if( characters( a->papszCandidates[i], WRPIME_MAX_CANDIDATE ) < 0 ) return( (PCSZ)"a candidate is too long, no UTF-8, or has a control character" );
    if( a->ulSelected >= ( a->cCandidates ? a->cCandidates : 1 ) ) return( (PCSZ)"the chosen candidate is none of them" );
    if( characters( a->pszMode, WRPIME_MAX_MODE ) < 0 ) return( (PCSZ)"the mode's name is too long, no UTF-8, or has a control character" );
    if( characters( a->pszKeys, WRPIME_MAX_KEYS ) < 0 ) return( (PCSZ)"the selection keys are too many, no UTF-8, or have a control character" );
    return( NULL );
}

/* WrpImeCheck has bounded all that comes to these: the longest answer, all
 * texts of four-byte characters, is under MAX_MESSAGE. */
static void put( const void *p, size_t n ) { memcpy( message + used, p, n ); used += (ULONG)n; }
static void put8( ULONG v ) { message[used++] = (unsigned char)v; }
static void put16( ULONG v ) { put8( v & 0xFF ); put8( v >> 8 & 0xFF ); }
static void put32( ULONG v ) { put16( v & 0xFFFF ); put16( v >> 16 ); }
static void put_text( const char *psz )
{
    size_t n = psz ? strlen( psz ) : 0;
    put16( (ULONG)n );
    if( n ) put( psz, n );
}

_Static_assert( 1 + 4 + 1 + 2 + 4 * WRPIME_MAX_COMMIT + 2 + 4 * WRPIME_MAX_COMPOSITION + 2 + 2 + 3 * WRPIME_MAX_SEGMENTS
                + 2 + WRPIME_MAX_CANDIDATES * ( 2 + 4 * WRPIME_MAX_CANDIDATE ) + 2 + 2 + 4 * WRPIME_MAX_MODE + 2 + 4 * WRPIME_MAX_KEYS <= MAX_MESSAGE, "any answer fits" );

static void put_answer( const unsigned char *seq, const WRPIMEANSWER *a )
{
    ULONG i;
    put8( ANSWER );
    put( seq, 4 );
    put8( a->fTaken != 0 );
    put_text( a->pszCommit );
    put_text( a->pszComposition );
    put16( a->ulCursor );
    put16( a->cSegments );
    for( i = 0; i < a->cSegments; i++ ) { put16( a->paSegments[i].cch ); put8( a->paSegments[i].usKind ); }
    put16( a->cCandidates );
    for( i = 0; i < a->cCandidates; i++ ) put_text( a->papszCandidates[i] );
    put16( a->ulSelected );
    put_text( a->pszMode );
    put_text( a->pszKeys );
}

/* Fill all cb bytes; *pfEnd: the stream ended before the first of them. */
static APIRET fill( PFNWRPIMEREAD pfnRead, unsigned char *p, ULONG cb, BOOL *pfEnd )
{
    ULONG got = 0, n;
    *pfEnd = FALSE;
    while( got < cb ) {
        APIRET rc = pfnRead( p + got, cb - got, &n );
        if( rc ) return( rc );
        if( !n ) {
            *pfEnd = got == 0;
            return( got ? ERROR_BAD_FORMAT : NO_ERROR );
        }
        got += n;
    }
    return( NO_ERROR );
}

static ULONG le32( const unsigned char *p ) { return( p[0] | (ULONG)p[1] << 8 | (ULONG)p[2] << 16 | (ULONG)p[3] << 24 ); }

APIRET WrpImeServeOver( const WRPIMEENGINE *pEngine, PVOID pv, PFNWRPIMEREAD pfnRead, PFNWRPIMEWRITE pfnWrite )
{
    unsigned char in[MAX_REQUEST];
    for( ;; ) {
        WRPIMEANSWER answer;
        ULONG cb, at, n;
        BOOL end;
        APIRET rc = fill( pfnRead, in, LENGTH, &end );
        if( rc || end ) return( rc );
        cb = le32( in );
        if( !cb || cb > sizeof( in ) ) return( ERROR_BAD_FORMAT );
        rc = fill( pfnRead, in, cb, &end );
        if( rc || end ) return( rc ? rc : ERROR_BAD_FORMAT );
        memset( &answer, 0, sizeof( answer ) );
        used = LENGTH;
        if( in[0] == HELLO && cb == 5 ) {
            put8( HELLO );
            put32( VERSION );
            if( characters( pEngine->pszLabels, WRPIME_MAX_LABELS ) < 0 ) return( ERROR_INVALID_DATA );
            put_text( pEngine->pszLabels );
        } else {
            /* The request's number is in[1..5]. */
            if( in[0] == FOCUS && cb == 6 ) {
                pEngine->pfnFocus( pv, in[5] != 0, &answer );
            } else if( in[0] == KEY && cb == 14 ) {
                WRPIMEKEY key;
                key.fsFlags = (USHORT)( in[5] | in[6] << 8 );
                key.usVk = (USHORT)( in[7] | in[8] << 8 );
                key.ucScan = in[9];
                key.ulChar = le32( in + 10 );
                pEngine->pfnKey( pv, &key, &answer );
            } else if( in[0] == CHOOSE && cb == 7 ) {
                pEngine->pfnChoose( pv, (ULONG)( in[5] | in[6] << 8 ), &answer );
            } else {
                return( ERROR_BAD_FORMAT );
            }
            if( WrpImeCheck( &answer ) ) return( ERROR_INVALID_DATA );
            put_answer( in + 1, &answer );
        }
        cb = used;
        used = 0;
        put32( cb - LENGTH );
        for( at = 0; at < cb; at += n ) {
            rc = pfnWrite( message + at, cb - at, &n );
            if( rc ) return( rc );
            /* Nobody listens any more. */
            if( !n ) return( NO_ERROR );
        }
    }
}

static APIRET from_warpine( PVOID p, ULONG cb, PULONG pcb ) { return( DosRead( 0, p, cb, pcb ) ); }
static APIRET to_warpine( const VOID *p, ULONG cb, PULONG pcb ) { return( DosWrite( 1, (PVOID)p, cb, pcb ) ); }

APIRET WrpImeServe( const WRPIMEENGINE *pEngine, PVOID pv )
{
    return( WrpImeServeOver( pEngine, pv, from_warpine, to_warpine ) );
}
