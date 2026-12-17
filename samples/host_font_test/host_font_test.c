/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * host_font_test.c - the host's fonts offered to PM programs (ADR-0205)
 *
 * GpiQueryFonts: the count of fonts not returned, plReqFonts back as the
 * count returned, every family once with its lMatch; a face name choosing
 * its family ("Helv" is IBM Plex Sans), QF_PRIVATE alone none. With the
 * argument "host" a host family "WRP Test Mono" (the test's own font
 * directory) must be listed as fixed pitch and drawn by GpiCreateLogFont;
 * without it, it must not be.
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#include <os2.h>
#include <string.h>
#include <stdio.h>

#define HOST_FACE  "WRP Test Mono"
#define LCID_HOST  1L
/* Every face the host index keeps (4096) and IBM Plex's: a run that
 * reads the host's configuration lists its system fonts too. */
#define MAX_FONTS  4200

static int passed, total;

static void check( const char *name, BOOL ok )
{
    char  line[160];
    ULONG written;
    total++;
    if( ok ) passed++;
    snprintf( line, sizeof( line ), "host_font_test: %s: %s\r\n", name, ok ? "ok" : "FAIL" );
    DosWrite( 1, line, strlen( line ), &written );
}

static FONTMETRICS fm[MAX_FONTS];

/* The fonts named face (NULL: all), into fm; their count. */
static LONG query( HPS hps, ULONG fl, PSZ face, LONG *rest )
{
    LONG n = MAX_FONTS;
    *rest = GpiQueryFonts( hps, fl, face, &n, sizeof( FONTMETRICS ), fm );
    return( n );
}

int main( int argc, char **argv )
{
    HAB         hab = WinInitialize( 0 );
    HMQ         hmq = WinCreateMsgQueue( hab, 0 );
    HPS         hps = WinGetScreenPS( HWND_DESKTOP );
    BOOL        host = argc > 1 && strcmp( argv[1], "host" ) == 0;
    LONG        n, rest, want = 0, i, found = -1, all, plex_mono = 0, regular = -1, bold = -1;
    FATTRS      fat;
    FONTMETRICS mine;
    char        line[64];
    ULONG       written;

    all = GpiQueryFonts( hps, QF_PUBLIC, NULL, &want, sizeof( FONTMETRICS ), NULL );
    check( "none asked for: all of them not returned, plReqFonts 0", all >= 3 && want == 0 );
    n = query( hps, QF_PUBLIC, NULL, &rest );
    check( "all returned: plReqFonts their count, none left", n == all && rest == 0 );
    for( i = 0; i < n; i++ ) {
        if( fm[i].lMatch != i + 1 ) break;
        if( strcmp( fm[i].szFamilyname, HOST_FACE ) == 0 ) {
            found = i;
            /* Each face apart (round nine D1): the regular one by the
             * family's name, the bold one by its own. */
            if( strcmp( fm[i].szFacename, HOST_FACE ) == 0 && !( fm[i].fsSelection & FM_SEL_BOLD ) ) regular = i;
            if( strcmp( fm[i].szFacename, HOST_FACE " Bold" ) == 0 && ( fm[i].fsSelection & FM_SEL_BOLD ) ) bold = i;
        }
        if( strcmp( fm[i].szFamilyname, "IBM Plex Mono" ) == 0 ) plex_mono++;
    }
    check( "each family numbered by lMatch from 1", i == n );
    check( "IBM Plex's three first", n >= 3 && strcmp( fm[0].szFamilyname, "IBM Plex Mono" ) == 0
                                      && strcmp( fm[1].szFamilyname, "IBM Plex Sans" ) == 0
                                      && strcmp( fm[2].szFamilyname, "IBM Plex Serif" ) == 0
                                      && ( fm[0].fsType & FM_TYPE_FIXED ) && !( fm[1].fsType & FM_TYPE_FIXED )
                                      && ( fm[0].fsDefn & FM_DEFN_OUTLINE ) );
    want = 1;
    rest = GpiQueryFonts( hps, QF_PUBLIC, NULL, &want, sizeof( FONTMETRICS ), fm );
    check( "one asked for: one returned, the rest counted", want == 1 && rest == all - 1 );
    n = query( hps, QF_PUBLIC, "Helv", &rest );
    check( "Helv: IBM Plex Sans", n == 1 && rest == 0 && strcmp( fm[0].szFamilyname, "IBM Plex Sans" ) == 0 );
    n = query( hps, QF_PRIVATE, NULL, &rest );
    check( "QF_PRIVATE alone: no fonts", n == 0 && rest == 0 );
    n = query( hps, QF_PUBLIC, "No Such Face", &rest );
    check( "a name of no font: none", n == 0 && rest == 0 );
    n = query( hps, QF_PUBLIC, HOST_FACE, &rest );
    if( host ) {
        check( "the host's family listed", found >= 3 );
        /* The test's font directory holds IBM Plex Mono too: it is drawn
           with the embedded face, so listed once, as Warpine's. */
        check( "an installed IBM Plex listed once", plex_mono == 1 );
        check( "... by its name, fixed pitch", n == 1 && strcmp( fm[0].szFamilyname, HOST_FACE ) == 0
                                               && ( fm[0].fsType & FM_TYPE_FIXED ) );
        check( "each face of the family listed: regular and bold", regular >= 3 && bold >= 3 && regular != bold );
        n = query( hps, QF_PUBLIC, HOST_FACE " Bold", &rest );
        check( "... the bold face by its own name", n == 1 && ( fm[0].fsSelection & FM_SEL_BOLD )
                                                    && strcmp( fm[0].szFacename, HOST_FACE " Bold" ) == 0 );
    } else {
        check( "no host fonts: the family not listed", found < 0 && n == 0 );
    }
    memset( &fat, 0, sizeof( fat ) );
    fat.usRecordLength = sizeof( fat );
    fat.fsFontUse = FATTR_FONTUSE_OUTLINE;
    strcpy( fat.szFacename, HOST_FACE " Bold" );
    check( "GpiCreateLogFont with the face name", GpiCreateLogFont( hps, NULL, LCID_HOST, &fat ) != GPI_ERROR );
    GpiSetCharSet( hps, LCID_HOST );
    GpiQueryFontMetrics( hps, sizeof( mine ), &mine );
    if( host ) {
        check( "... draws with the host's face, bold asked for", strcmp( mine.szFamilyname, HOST_FACE ) == 0
                                                                 && ( mine.fsSelection & FM_SEL_BOLD ) );
    } else {
        check( "... else with IBM Plex (Mono, by its name's word)", strcmp( mine.szFamilyname, "IBM Plex Mono" ) == 0 );
    }
    GpiSetCharSet( hps, LCID_DEFAULT );
    GpiDeleteSetId( hps, LCID_HOST );
    WinReleasePS( hps );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    snprintf( line, sizeof( line ), "host_font_test: done %d/%d\r\n", passed, total );
    DosWrite( 1, line, strlen( line ), &written );
    return( passed == total ? 0 : 1 );
}
