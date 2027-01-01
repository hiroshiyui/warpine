/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * kept_data_test.c - what a user has on drive C still opens in a later
 * Warpine (ADR-0252).
 *
 *   kept_data_test make            leaves it: values in the user profile and
 *                                  in a profile of its own, a window's place,
 *                                  a folder and a program object, a file's
 *                                  extended attribute and attributes, and a
 *                                  metafile
 *   kept_data_test check           checks it, and C:\DATA\KEPT.MSG, which
 *                                  os2msg made
 *   kept_data_test make package    the same for a package: a value in its
 *   kept_data_test check package   profile and a file in its folder
 *
 * tools/old_data.sh ran "make" on an older release and kept drive C in
 * tests/old_data; the integration test runs "check" on it, and with no
 * argument the program does both.
 *
 * Each check prints "ok   <name>" or "FAIL <name>: got ...", then
 * "kept_data_test: done <passed>/<total>".
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DEV
#define INCL_DOS
#define INCL_DOSERRORS
#define INCL_WINSHELLDATA
#define INCL_WINPROGRAMLIST
#define INCL_WINWORKPLACE
#define INCL_GPIMETAFILES
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define APP       "KeptDataTest"
#define DATA      "C:\\DATA"
#define PRIVATE   DATA "\\KEPT.INI"
#define NOTES     DATA "\\NOTES.TXT"
#define PICTURE   DATA "\\KEPT.MET"
#define MESSAGES  DATA "\\KEPT.MSG"
#define TEXT      "a line; with \"quotes\", a \\ and \x84\x94\x81"
#define SUBJECT   "What was kept"
#define BOX_X     20
#define BOX_Y     10

static int passed, total;

static void check( const char *name, LONG got, LONG want )
{
    total++;
    if( got == want ) { passed++; printf( "ok   %s\n", name ); }
    else printf( "FAIL %s: got %ld, want %ld\n", name, (long)got, (long)want );
}

/* ---------- profiles ---------- */

static void make_profile( HINI hini )
{
    BYTE every[ 256 ];
    int  i;
    for( i = 0; i < 256; i++ ) every[ i ] = (BYTE)i;
    check( "PrfWriteProfileString", PrfWriteProfileString( hini, APP, "Text", TEXT ), TRUE );
    check( "PrfWriteProfileData", PrfWriteProfileData( hini, APP, "Bytes", every, sizeof every ), TRUE );
}

static void check_profile( const char *which, HINI hini )
{
    char  name[ 60 ], text[ 80 ];
    BYTE  every[ 256 ];
    ULONG cb = sizeof every;
    int   i, same = 1;
    text[ 0 ] = 0;
    PrfQueryProfileString( hini, APP, "Text", "", text, sizeof text );
    sprintf( name, "the text in the %s profile", which );
    check( name, strcmp( text, TEXT ), 0 );
    memset( every, 0, sizeof every );
    PrfQueryProfileData( hini, APP, "Bytes", every, &cb );
    for( i = 0; i < 256; i++ ) same = same && every[ i ] == (BYTE)i;
    sprintf( name, "every byte in the %s profile", which );
    check( name, same && cb == 256, TRUE );
}

static void own_profile( HAB hab, int make )
{
    HINI hini = PrfOpenProfile( hab, PRIVATE );
    check( "PrfOpenProfile", hini != NULLHANDLE, TRUE );
    if( make ) make_profile( hini ); else check_profile( "program's", hini );
    PrfCloseProfile( hini );
}

/* ---------- a window's place ---------- */

static HWND frame( void )
{
    FRAMECDATA fcd;
    memset( &fcd, 0, sizeof fcd );
    fcd.cb = sizeof fcd;
    fcd.flCreateFlags = FCF_TITLEBAR | FCF_SIZEBORDER;
    return( WinCreateWindow( HWND_DESKTOP, WC_FRAME, "Kept", 0, 0, 0, 0, 0, NULLHANDLE, HWND_TOP, 1, &fcd, NULL ) );
}

static void window_place( int make )
{
    HWND hwnd = frame();
    SWP  swp;
    if( make ) {
        WinSetWindowPos( hwnd, NULLHANDLE, 120, 80, 400, 300, SWP_MOVE | SWP_SIZE );
        check( "WinStoreWindowPos", WinStoreWindowPos( APP, "Place", hwnd ), TRUE );
    } else {
        check( "WinRestoreWindowPos", WinRestoreWindowPos( APP, "Place", hwnd ), TRUE );
        WinQueryWindowPos( hwnd, &swp );
        check( "the window's place", swp.x == 120 && swp.y == 80 && swp.cx == 400 && swp.cy == 300, TRUE );
    }
    WinDestroyWindow( hwnd );
}

/* ---------- the desktop's objects ---------- */

static void make_objects( void )
{
    check( "a folder object", WinCreateObject( "WPFolder", "Kept Folder", "OBJECTID=<KEPT_FOLDER>", "<WP_DESKTOP>", CO_REPLACEIFEXISTS ) != NULLHANDLE, TRUE );
    check( "a program object", WinCreateObject( "WPProgram", "Kept Program", "EXENAME=C:\\DATA\\TOOL.EXE;PARAMETERS=/A \"b c\";OBJECTID=<KEPT_PROGRAM>",
                                                "<WP_DESKTOP>", CO_REPLACEIFEXISTS ) != NULLHANDLE, TRUE );
}

static void check_objects( void )
{
    union { PROGTITLE title; char room[ 2048 ]; } list;
    HOBJECT   folder = WinQueryObject( "<KEPT_FOLDER>" ), program = WinQueryObject( "<KEPT_PROGRAM>" );
    PROGTITLE *t = &list.title;
    ULONG     count = 0, i, seen = 0;
    check( "the folder by its ID", folder != NULLHANDLE, TRUE );
    check( "the program by its ID", program != NULLHANDLE, TRUE );
    memset( &list, 0, sizeof list );
    PrfQueryProgramTitles( HINI_USERPROFILE, SGH_ROOT, t, sizeof list, &count );
    for( i = 0; i < count && i < sizeof list / sizeof *t; i++ )
        if( t[ i ].hprog == (HPROGRAM)program && t[ i ].pszTitle && strcmp( t[ i ].pszTitle, "Kept Program" ) == 0 ) seen++;
    check( "the program on the desktop, with its title", (LONG)seen, 1 );
}

/* ---------- a file's extended attribute and attributes ---------- */

/* Of an odd length, so the structures have no gap before the value. */
#define EA_NAME ".COMMENTS"
#define FEA_BYTES ( 4 + 8 + sizeof EA_NAME + 4 + sizeof SUBJECT - 1 )
typedef struct { ULONG cbList, next; BYTE fEA, cbName; USHORT cbValue; char name[ sizeof EA_NAME ]; USHORT type, len; char text[ sizeof SUBJECT - 1 ]; } ONE_FEA;
typedef struct { ULONG cbList, next; BYTE cbName; char name[ sizeof EA_NAME ]; } ONE_GEA;

static void make_file( void )
{
    EAOP2       eaop;
    ONE_FEA     fea;
    FILESTATUS3 status;
    HFILE       file;
    ULONG       action, done;
    check( "DosOpen", DosOpen( NOTES, &file, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                               OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYREADWRITE, NULL ), NO_ERROR );
    DosWrite( file, "notes\r\n", 7, &done );
    DosClose( file );
    memset( &fea, 0, sizeof fea );
    fea.cbList = FEA_BYTES;
    fea.cbName = sizeof EA_NAME - 1;
    fea.cbValue = sizeof SUBJECT - 1 + 4;
    strcpy( fea.name, EA_NAME );
    fea.type = 0xFFFD; /* EAT_ASCII */
    fea.len = sizeof SUBJECT - 1;
    memcpy( fea.text, SUBJECT, sizeof SUBJECT - 1 );
    eaop.fpGEA2List = NULL;
    eaop.fpFEA2List = (PFEA2LIST)&fea;
    eaop.oError = 0;
    check( "the extended attribute set", DosSetPathInfo( NOTES, FIL_QUERYEASIZE, &eaop, sizeof eaop, 0 ), NO_ERROR );
    DosQueryPathInfo( NOTES, FIL_STANDARD, &status, sizeof status );
    status.attrFile |= FILE_HIDDEN | FILE_ARCHIVED;
    check( "the attributes set", DosSetPathInfo( NOTES, FIL_STANDARD, &status, sizeof status, 0 ), NO_ERROR );
}

static void check_file( void )
{
    EAOP2       eaop;
    ONE_FEA     fea;
    ONE_GEA     gea;
    FILESTATUS3 status;
    memset( &fea, 0, sizeof fea );
    memset( &gea, 0, sizeof gea );
    memset( &status, 0, sizeof status );
    gea.cbList = sizeof gea;
    gea.cbName = sizeof EA_NAME - 1;
    strcpy( gea.name, EA_NAME );
    fea.cbList = sizeof fea;
    eaop.fpGEA2List = (PGEA2LIST)&gea;
    eaop.fpFEA2List = (PFEA2LIST)&fea;
    eaop.oError = 0;
    check( "the extended attribute read", DosQueryPathInfo( NOTES, FIL_QUERYEASFROMLIST, &eaop, sizeof eaop ), NO_ERROR );
    check( "the extended attribute's text", fea.type == 0xFFFD && fea.len == sizeof SUBJECT - 1 && memcmp( fea.text, SUBJECT, sizeof SUBJECT - 1 ) == 0, TRUE );
    DosQueryPathInfo( NOTES, FIL_STANDARD, &status, sizeof status );
    check( "the attributes", (LONG)( status.attrFile & ( FILE_HIDDEN | FILE_ARCHIVED | FILE_SYSTEM | FILE_READONLY ) ), FILE_HIDDEN | FILE_ARCHIVED );
}

/* ---------- a metafile ---------- */

static void make_picture( HAB hab )
{
    DEVOPENSTRUC dop;
    SIZEL        sizl = { 0, 0 };
    POINTL       p;
    HDC          hdc;
    HPS          hps;
    HMF          hmf;
    memset( &dop, 0, sizeof dop );
    dop.pszDriverName = "DISPLAY";
    dop.pszComment = "Kept";
    hdc = DevOpenDC( hab, OD_METAFILE, "*", 5, (PDEVOPENDATA)&dop, NULLHANDLE );
    hps = GpiCreatePS( hab, hdc, &sizl, PU_PELS | GPIA_ASSOC );
    GpiSetColor( hps, CLR_BLUE );
    p.x = BOX_X; p.y = BOX_Y; GpiMove( hps, &p );
    p.x = BOX_X + 40; p.y = BOX_Y + 30; GpiBox( hps, DRO_FILL, &p, 0, 0 );
    GpiAssociate( hps, NULLHANDLE );
    GpiDestroyPS( hps );
    hmf = DevCloseDC( hdc );
    DosDelete( PICTURE );
    check( "GpiSaveMetaFile", GpiSaveMetaFile( hmf, PICTURE ), TRUE );
}

static void check_picture( HAB hab )
{
    SIZEL             sizl = { 100, 60 };
    BITMAPINFOHEADER2 head;
    POINTL            in = { BOX_X + 10, BOX_Y + 10 }, out = { 90, 55 };
    HDC               hdc = DevOpenDC( hab, OD_MEMORY, "*", 0, NULL, NULLHANDLE );
    HPS               hps = GpiCreatePS( hab, hdc, &sizl, PU_PELS | GPIA_ASSOC );
    HBITMAP           hbm;
    HMF               hmf = GpiLoadMetaFile( hab, PICTURE );
    char              said[ 16 ];
    memset( &head, 0, sizeof head );
    head.cbFix = sizeof head;
    head.cx = 100; head.cy = 60; head.cPlanes = 1; head.cBitCount = 24;
    hbm = GpiCreateBitmap( hps, &head, 0, NULL, NULL );
    GpiSetBitmap( hps, hbm );
    GpiErase( hps );
    said[ 0 ] = 0;
    check( "GpiLoadMetaFile", hmf != NULLHANDLE && hmf != (HMF)GPI_ERROR, TRUE );
    check( "GpiPlayMetaFile", GpiPlayMetaFile( hps, hmf, 0, NULL, NULL, sizeof said, said ) != GPI_ERROR, TRUE );
    check( "the metafile's description", strcmp( said, "Kept" ), 0 );
    check( "the metafile's box", GpiQueryPel( hps, &in ), CLR_BLUE );
    check( "nothing beside the box", GpiQueryPel( hps, &out ) != CLR_BLUE, TRUE );
    GpiDeleteMetaFile( hmf );
    GpiSetBitmap( hps, NULLHANDLE );
    GpiDeleteBitmap( hbm );
    GpiDestroyPS( hps );
    DevCloseDC( hdc );
}

/* ---------- a message file ---------- */

static void check_messages( void )
{
    char  text[ 100 ];
    PCHAR args[ 1 ];
    ULONG cb = 0;
    args[ 0 ] = "C:\\X";
    memset( text, 0, sizeof text );
    check( "DosGetMessage", DosGetMessage( args, 1, text, sizeof text - 1, 1, MESSAGES, &cb ), NO_ERROR );
    check( "the message", strncmp( text, "KPT0001: The file C:\\X was kept.", 32 ), 0 );
}

/* ---------- a package's ---------- */

static void package_data( int make )
{
    HFILE file;
    ULONG action, done = 0;
    char  text[ 8 ];
    if( make ) make_profile( HINI_USERPROFILE ); else check_profile( "package's", HINI_USERPROFILE );
    memset( text, 0, sizeof text );
    check( "the package's file", DosOpen( "KEPT.TXT", &file, &action, 0, FILE_NORMAL,
                                          make ? OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS : OPEN_ACTION_OPEN_IF_EXISTS,
                                          OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYREADWRITE, NULL ), NO_ERROR );
    if( make ) DosWrite( file, "kept", 4, &done );
    else { DosRead( file, text, 4, &done ); check( "what is in it", strcmp( text, "kept" ), 0 ); }
    DosClose( file );
}

int main( int argc, char **argv )
{
    HAB hab = WinInitialize( 0 );
    HMQ hmq = WinCreateMsgQueue( hab, 0 );
    int both = argc < 2;
    int makes = both || strcmp( argv[ 1 ], "make" ) == 0, checks = both || strcmp( argv[ 1 ], "check" ) == 0;
    if( argc > 2 && strcmp( argv[ 2 ], "package" ) == 0 ) {
        package_data( makes );
    } else {
        if( makes ) {
            DosCreateDir( DATA, NULL );
            make_profile( HINI_USERPROFILE );
            own_profile( hab, TRUE );
            window_place( TRUE );
            make_objects();
            make_file();
            make_picture( hab );
        }
        if( checks ) {
            check_profile( "user's", HINI_USERPROFILE );
            own_profile( hab, FALSE );
            window_place( FALSE );
            check_objects();
            check_file();
            check_picture( hab );
            if( !both ) check_messages();
        }
    }
    printf( "kept_data_test: done %d/%d\n", passed, total );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( passed == total ? 0 : 1 );
}
