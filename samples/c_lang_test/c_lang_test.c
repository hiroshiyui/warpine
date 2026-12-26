/* SPDX-License-Identifier: GPL-3.0-or-later
 *
 * c_lang_test - a program in its user's languages (ADR-0236). It loads its
 * texts as any OS/2 program does and shows them; that they come out in
 * Taiwanese Mandarin or Japanese is done by the files in folder LANG beside
 * it. Only the text that stands in its code (greeting_in_code) asks for the
 * languages itself.
 *
 *   warpine --language zh_TW:ja:en_US c_lang_test.exe
 *
 * `c_lang_test start ja_JP` starts it again as a program object does whose
 * Language is Japanese; that copy (`report`) writes C:\LANGTEST.TXT.
 */
#define INCL_DOS
#define INCL_DOSERRORS
#define INCL_WIN
#define INCL_WINPROGRAMLIST
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include "c_lang_test.h"

#define REPORT "C:\\LANGTEST.TXT"

static HAB hab;
static int n_checks = 0, n_passed = 0;

static void check( const char *what, int ok )
{
    printf( "c_lang_test: %s: %s\n", what, ok ? "ok" : "FAIL" );
    n_checks++;
    if( ok ) n_passed++;
}

/* A text in the program's code, in the first of the user's languages it
 * has. */
static const char *greeting_in_code( void )
{
    char languages[WRP_LANGUAGES_MAX] = "";
    WrpQueryLanguages( (PCSZ)"en:de:fr", (PSZ)languages, sizeof( languages ) );
    if( !strncmp( languages, "de", 2 ) ) return( "Guten Morgen" );
    if( !strncmp( languages, "fr", 2 ) ) return( "Bonjour" );
    return( "Good morning" );
}

static void show_strings( void )
{
    ULONG id;
    char  text[256];
    for( id = IDS_GREETING; id <= IDS_VERSION; id++ ) {
        LONG n = WinLoadString( hab, 0, id, sizeof( text ), (PSZ)text );
        if( n <= 0 || (size_t)n != strlen( text ) ) check( "WinLoadString", 0 );
        else printf( "string %lu: %s\n", (unsigned long)id, text );
    }
}

static void show_menu( void )
{
    static const ULONG items[] = { IDM_FILE, IDM_OPEN, IDM_QUIT, IDM_HELP };
    HWND  menu = WinLoadMenu( HWND_OBJECT, 0, ID_MENU );
    ULONG i;
    check( "WinLoadMenu", menu != NULLHANDLE );
    printf( "menu:" );
    for( i = 0; i < sizeof( items ) / sizeof( items[0] ); i++ ) {
        char text[80] = "";
        WinSendMsg( menu, MM_QUERYITEMTEXT, MPFROM2SHORT( items[i], sizeof( text ) ), MPFROMP( text ) );
        printf( " %s", text );
    }
    printf( "\n" );
    WinDestroyWindow( menu );
}

/* The key that quits: the one of the menu's language. */
static void show_keys( void )
{
    ACCELTABLE table;
    HACCEL     accel = WinLoadAccelTable( hab, 0, ID_MENU );
    memset( &table, 0, sizeof( table ) );
    check( "WinLoadAccelTable", accel != NULLHANDLE && WinCopyAccelTable( accel, &table, sizeof( table ) ) != 0 && table.cAccel == 1 );
    printf( "key: Ctrl+%c\n", table.aaccel[0].key );
    WinDestroyAccelTable( accel );
}

/* In a code page without Han characters and kana, a text in them counts as
 * missing; back in the first one, it is there again. */
static void change_code_page( void )
{
    char  before[256] = "", there[256] = "", back[256] = "";
    ULONG cps[4] = { 0 }, got = 0;
    DosQueryCp( sizeof( cps ), cps, &got );
    WinLoadString( hab, 0, IDS_GREETING, sizeof( before ), (PSZ)before );
    check( "DosSetProcessCp", DosSetProcessCp( 437 ) == NO_ERROR );
    WinLoadString( hab, 0, IDS_GREETING, sizeof( there ), (PSZ)there );
    check( "  the text in code page 437", !strcmp( there, "Good morning" ) );
    DosSetProcessCp( cps[0] );
    WinLoadString( hab, 0, IDS_GREETING, sizeof( back ), (PSZ)back );
    check( "  the text in the first one", !strcmp( back, before ) );
}

static void show_dialog( void )
{
    char title[80] = "", label[80] = "", ok[80] = "";
    HWND dlg = WinLoadDlg( HWND_DESKTOP, HWND_DESKTOP, WinDefDlgProc, 0, ID_ABOUT, NULL );
    check( "WinLoadDlg", dlg != NULLHANDLE );
    WinQueryWindowText( dlg, sizeof( title ), (PSZ)title );
    WinQueryDlgItemText( dlg, IDD_LABEL, sizeof( label ), (PSZ)label );
    WinQueryDlgItemText( dlg, DID_OK, sizeof( ok ), (PSZ)ok );
    printf( "dialog: %s / %s / %s\n", title, label, ok );
    WinDestroyWindow( dlg );
}

static void show_messages( void )
{
    PCHAR table[1] = { (PCHAR)"NOTES.TXT" };
    ULONG n, got;
    for( n = 1; n <= 2; n++ ) {
        char   text[256];
        APIRET rc = DosGetMessage( table, 1, (PCHAR)text, sizeof( text ) - 1, n, (PSZ)"APP.MSG", &got );
        if( rc != NO_ERROR ) { check( "DosGetMessage", 0 ); continue; }
        text[got] = '\0';
        printf( "message: %s%s", text, n == 2 ? "\n" : "" );
    }
}

/* What a copy started for another language found: in ASCII, as the two may
 * be in different code pages. */
static int report( void )
{
    char  languages[WRP_LANGUAGES_MAX] = "", dates[WRP_LANGUAGES_MAX] = "", text[256];
    ULONG cps[4] = { 0 }, got = 0;
    FILE *f = fopen( REPORT, "w" );
    if( !f ) return( 1 );
    WrpQueryLanguages( NULL, (PSZ)languages, sizeof( languages ) );
    WrpQueryLocale( WRP_LC_TIME, (PSZ)dates, sizeof( dates ) );
    DosQueryCp( sizeof( cps ), cps, &got );
    WinLoadString( hab, 0, IDS_FILES, sizeof( text ), (PSZ)text );
    fprintf( f, "languages %s dates %s codepage %lu translated %d\n", languages, dates, (unsigned long)cps[0], strcmp( text, "Files" ) != 0 );
    return( fclose( f ) != 0 );
}

static void start_in( const char *language )
{
    PROGDETAILS pd;
    char        self[CCHMAXPATH], env[128], line[200] = "";
    ULONG       i;
    DosQueryModuleName( 0, sizeof( self ), self );
    DosDelete( (PCSZ)REPORT );
    memset( env, 0, sizeof( env ) );
    snprintf( env, sizeof( env ) - 1, "LANGUAGE=%s", language );
    memset( &pd, 0, sizeof( pd ) );
    pd.Length = sizeof( pd );
    pd.progt.progc = PROG_DEFAULT;
    pd.progt.fbVisible = SHE_VISIBLE;
    pd.pszExecutable = (PSZ)self;
    pd.pszParameters = (PSZ)"report";
    pd.pszEnvironment = (PSZ)env;
    check( "WinStartApp", WinStartApp( NULLHANDLE, &pd, NULL, NULL, 0 ) != NULLHANDLE );
    for( i = 0; i < 100 && !strchr( line, '\n' ); i++ ) {
        FILE *f = fopen( REPORT, "r" );
        if( f ) {
            if( !fgets( line, sizeof( line ), f ) ) line[0] = '\0';
            fclose( f );
        }
        DosSleep( 100 );
    }
    printf( "started: %s", line );
}

int main( int argc, char **argv )
{
    HMQ  hmq;
    char languages[WRP_LANGUAGES_MAX];
    hab = WinInitialize( 0 );
    hmq = WinCreateMsgQueue( hab, 0 );
    if( argc > 1 && !strcmp( argv[1], "report" ) ) return( report() );
    if( argc > 2 && !strcmp( argv[1], "start" ) ) start_in( argv[2] );
    else {
        check( "WrpQueryLanguages", WrpQueryLanguages( NULL, (PSZ)languages, sizeof( languages ) ) == NO_ERROR );
        printf( "languages: %s\n", languages );
        check( "  a buffer too small", WrpQueryLanguages( NULL, (PSZ)languages, 2 ) == ERROR_BUFFER_OVERFLOW );
        printf( "in code: %s\n", greeting_in_code() );
        show_strings();
        show_menu();
        show_keys();
        show_dialog();
        show_messages();
        change_code_page();
    }
    printf( "c_lang_test: done %d/%d\n", n_passed, n_checks );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( n_passed == n_checks ? 0 : 1 );
}
