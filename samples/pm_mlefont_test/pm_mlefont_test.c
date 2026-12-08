/* SPDX-License-Identifier: GPL-3.0-or-later */
/* pm_mlefont_test - an MLE's font, colours, tabs and vertical limit:
 * MLM_SETFONT / MLM_QUERYFONT (a FATTRS; NULL the system font),
 * MLM_SETTEXTCOLOR / MLM_SETBACKCOLOR and their queries in MLE_INDEX and
 * MLE_RGB modes (kept as its PP_FOREGROUNDCOLOR / PP_BACKGROUNDCOLOR),
 * and MLM_SETFORMATRECT with MLFFMTRECT_LIMITVERT. A GUI script then
 * clicks into the MLE (screen (200, 380)) and types Tab, "x" and three
 * Enters: the Tab goes into the text; the Enter that would take the text
 * below the 40-pel format rectangle sends MLN_PIXVERTOVERFLOW, whose
 * owner makes the rectangle a row taller and answers TRUE, so it is typed
 * after all; the next one finds no more room. A rectangle the text
 * already passes is refused (MLM_SETFORMATRECT FALSE, with the
 * overflow). After the typing, messages past the limits are refused and
 * the owner told: MLM_SETFONT with a font whose rows no longer fit
 * (MLN_OVERFLOW, MLFEFR_FONT), MLM_IMPORT past the text limit
 * (MLFETL_TEXTBYTES), and a WM_CHAR past it (MLN_TEXTOVERFLOW with the
 * bytes over, sent while the key is handled). Prints one ok / FAIL line
 * per check, then
 * "pm_mlefont_test: done <passed>/<total>". */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define ID_MLE     10
#define ID_TIMER   1
#define LIMIT_H    40           /* two rows of the system font (16 pels) */

static int  passed, total, ticks, overflows;
static LONG overflow_pels;
static int   text_overflows;
static LONG  text_over;
static ULONG overflow_causes;
static LONG  font_vert_over = -1, import_bytes_over = -1;
static char  transfer[ 16 ];
static HWND mle;

static void check( const char *what, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "pm_mlefont_test: %s: %s\n", what, ok ? "ok" : "FAIL" );
    fflush( stdout );
}

#define SEND( m, a, b ) ( (LONG)WinSendMsg( mle, (m), MPFROMLONG( a ), MPFROMLONG( b ) ) )

static void font_checks( void )
{
    FATTRS fat;
    ULONG  id, rgb;
    char   pp[ 64 ];

    memset( &fat, 0, sizeof( fat ) );
    fat.usRecordLength = sizeof( fat );
    check( "MLM_QUERYFONT: the system font at first",
           (LONG)WinSendMsg( mle, MLM_QUERYFONT, MPFROMP( &fat ), 0 ) == TRUE && fat.szFacename[ 0 ] != '\0' );

    memset( &fat, 0, sizeof( fat ) );
    fat.usRecordLength = sizeof( fat );
    fat.fsSelection = FATTR_SEL_BOLD;
    strcpy( fat.szFacename, "Courier" );
    fat.lMaxBaselineExt = 20;
    check( "MLM_SETFONT a bold Courier", (LONG)WinSendMsg( mle, MLM_SETFONT, MPFROMP( &fat ), 0 ) == TRUE );
    memset( &fat, 0, sizeof( fat ) );
    fat.usRecordLength = sizeof( fat );
    check( "MLM_QUERYFONT: not the system font",
           (LONG)WinSendMsg( mle, MLM_QUERYFONT, MPFROMP( &fat ), 0 ) == FALSE );
    check( "  bold", ( fat.fsSelection & FATTR_SEL_BOLD ) != 0 );
    check( "  a monospaced face", strstr( fat.szFacename, "Mono" ) != NULL );
    check( "  its line near the one asked", fat.lMaxBaselineExt >= 17 && fat.lMaxBaselineExt <= 23 );
    check( "the MLE's own PP_FONTNAMESIZE",
           WinQueryPresParam( mle, PP_FONTNAMESIZE, 0, &id, sizeof( pp ), pp, QPF_NOINHERIT ) > 0 );
    check( "MLM_SETFONT NULL", (LONG)WinSendMsg( mle, MLM_SETFONT, 0, 0 ) == TRUE );
    check( "  the system font again", (LONG)WinSendMsg( mle, MLM_QUERYFONT, MPFROMP( &fat ), 0 ) == TRUE );

    check( "MLM_QUERYTEXTCOLOR: black", SEND( MLM_QUERYTEXTCOLOR, MLE_INDEX, 0 ) == CLR_BLACK );
    check( "MLM_SETTEXTCOLOR red returns black", SEND( MLM_SETTEXTCOLOR, CLR_RED, MLE_INDEX ) == CLR_BLACK );
    check( "  red as RGB", SEND( MLM_QUERYTEXTCOLOR, MLE_RGB, 0 ) == 0x00FF0000L );
    rgb = 0;
    check( "  the MLE's PP_FOREGROUNDCOLOR",
           WinQueryPresParam( mle, PP_FOREGROUNDCOLOR, 0, &id, sizeof( rgb ), &rgb, QPF_NOINHERIT ) == sizeof( rgb )
           && rgb == 0x00FF0000L );
    check( "MLM_SETBACKCOLOR yellow (RGB) returns white",
           SEND( MLM_SETBACKCOLOR, 0x00FFFF00L, MLE_RGB ) == 0x00FFFFFFL );
    check( "  yellow as an index", SEND( MLM_QUERYBACKCOLOR, MLE_INDEX, 0 ) == CLR_YELLOW );
}

/* Messages past the format rectangle and the text limit: refused, and
 * the owner told. */
static void limit_checks( void )
{
    FATTRS fat;
    LONG   len = SEND( MLM_QUERYTEXTLENGTH, 0, 0 );
    IPT    ipt = 0;

    memset( &fat, 0, sizeof( fat ) );
    fat.usRecordLength = sizeof( fat );
    strcpy( fat.szFacename, "Courier" );
    fat.lMaxBaselineExt = 32;
    check( "MLM_SETFONT whose rows do not fit is refused",
           (LONG)WinSendMsg( mle, MLM_SETFONT, MPFROMP( &fat ), 0 ) == FALSE );
    check( "  the system font kept", (LONG)WinSendMsg( mle, MLM_QUERYFONT, MPFROMP( &fat ), 0 ) == TRUE );

    SEND( MLM_SETTEXTLIMIT, len, 0 );
    SEND( MLM_SETSEL, 0, 0 );
    check( "a key past the text limit is taken",
           (LONG)WinSendMsg( mle, WM_CHAR, MPFROMSH2CH( KC_CHAR, 1, 0 ), MPFROM2SHORT( 'q', 0 ) ) == TRUE );
    check( "  the owner heard MLN_TEXTOVERFLOW", text_overflows == 1 );
    check( "  one byte over", text_over == 1 );
    check( "  the text unchanged", SEND( MLM_QUERYTEXTLENGTH, 0, 0 ) == len );

    memcpy( transfer, "yy", 2 );
    SEND( MLM_SETIMPORTEXPORT, (ULONG)transfer, sizeof( transfer ) );
    SEND( MLM_FORMAT, MLFIE_NOTRANS, 0 );
    check( "MLM_IMPORT past the text limit is refused", SEND( MLM_IMPORT, (ULONG)&ipt, 2 ) == 0 );
}

static MRESULT EXPENTRY ClientWndProc( HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2 )
{
    switch( msg ) {
    case WM_CONTROL:
        if( SHORT1FROMMP( mp1 ) == ID_MLE && SHORT2FROMMP( mp1 ) == MLN_PIXVERTOVERFLOW ) {
            overflows++;
            overflow_pels = LONGFROMMP( mp2 );
            /* The first time, room for one more row, and the key again. */
            if( overflows == 1 ) {
                RECTL rcl;
                rcl.xLeft = 0; rcl.yBottom = 0; rcl.xRight = 300; rcl.yTop = LIMIT_H + 16;
                WinSendMsg( mle, MLM_SETFORMATRECT, MPFROMP( &rcl ), MPFROMLONG( MLFFMTRECT_LIMITVERT ) );
                return( (MRESULT)TRUE );
            }
        }
        if( SHORT1FROMMP( mp1 ) == ID_MLE && SHORT2FROMMP( mp1 ) == MLN_TEXTOVERFLOW ) {
            text_overflows++;
            text_over = LONGFROMMP( mp2 );
            return( (MRESULT)FALSE );       /* the key stays refused */
        }
        if( SHORT1FROMMP( mp1 ) == ID_MLE && SHORT2FROMMP( mp1 ) == MLN_OVERFLOW ) {
            POVERFLOW po = (POVERFLOW)PVOIDFROMMP( mp2 );
            overflow_causes |= po->afErrInd;
            if( po->afErrInd & MLFEFR_FONT ) font_vert_over = po->pixVertOver;
            if( po->afErrInd & MLFETL_TEXTBYTES ) import_bytes_over = po->nBytesOver;
        }
        return( 0 );
    case WM_TIMER:
        if( ++ticks == 4 ) {
            char text[ 64 ];
            WinQueryWindowText( mle, sizeof( text ), text );
            check( "the typed Tab is in the text", strncmp( text, "a\tx", 3 ) == 0 );
            check( "three rows: the owner made room, the fourth refused", SEND( MLM_QUERYLINECOUNT, 0, 0 ) == 3 );
            check( "MLN_PIXVERTOVERFLOW to the owner twice", overflows == 2 );
            check( "  by the pels past the rectangle", overflow_pels == 4 * 16 - ( LIMIT_H + 16 ) );
            limit_checks();
        } else if( ticks == 5 ) {
            check( "MLN_OVERFLOW for the font (MLFEFR_FONT)", ( overflow_causes & MLFEFR_FONT ) != 0 );
            check( "  pixVertOver: the taller rows past the rectangle", font_vert_over > 0 );
            check( "MLN_OVERFLOW for the import (MLFETL_TEXTBYTES)", ( overflow_causes & MLFETL_TEXTBYTES ) != 0 );
            check( "  nBytesOver", import_bytes_over == 2 );
            printf( "pm_mlefont_test: done %d/%d\n", passed, total );
            fflush( stdout );
            WinPostMsg( hwnd, WM_QUIT, 0, 0 );
        }
        return( 0 );
    case WM_PAINT: {
        RECTL r;
        HPS   hps = WinBeginPaint( hwnd, NULLHANDLE, &r );
        WinFillRect( hps, &r, CLR_WHITE );
        WinEndPaint( hps );
        return( 0 );
    }
    }
    return( WinDefWindowProc( hwnd, msg, mp1, mp2 ) );
}

int main( void )
{
    HAB   hab = WinInitialize( 0 );
    HMQ   hmq = WinCreateMsgQueue( hab, 0 );
    ULONG fl = FCF_TITLEBAR | FCF_SYSMENU | FCF_BORDER;
    HWND  frame, client;
    RECTL rcl;
    QMSG  qmsg;

    WinRegisterClass( hab, "MleFont", ClientWndProc, CS_SIZEREDRAW, 0 );
    frame = WinCreateStdWindow( HWND_DESKTOP, 0, &fl, "MleFont", "MLE fonts", 0, NULLHANDLE, 1, &client );
    WinSetWindowPos( frame, HWND_TOP, 100, 300, 400, 200, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE );
    mle = WinCreateWindow( client, WC_MLE, "a", WS_VISIBLE | MLS_BORDER, 10, 10, 370, 150, client, HWND_TOP,
                           ID_MLE, NULL, NULL );
    font_checks();

    rcl.xLeft = 0; rcl.yBottom = 0; rcl.xRight = 300; rcl.yTop = 8;
    check( "a rectangle the text passes is refused",
           (LONG)WinSendMsg( mle, MLM_SETFORMATRECT, MPFROMP( &rcl ), MPFROMLONG( MLFFMTRECT_LIMITVERT ) ) == FALSE );
    check( "  its height replaced by the overflow", rcl.yTop == 16 - 8 );
    rcl.xLeft = 0; rcl.yBottom = 0; rcl.xRight = 300; rcl.yTop = LIMIT_H;
    check( "MLM_SETFORMATRECT with MLFFMTRECT_LIMITVERT",
           (LONG)WinSendMsg( mle, MLM_SETFORMATRECT, MPFROMP( &rcl ), MPFROMLONG( MLFFMTRECT_LIMITVERT ) ) == TRUE );
    SEND( MLM_SETSEL, 1, 1 );

    WinStartTimer( hab, client, ID_TIMER, 1000 );
    while( WinGetMsg( hab, &qmsg, NULLHANDLE, 0, 0 ) ) WinDispatchMsg( hab, &qmsg );

    WinDestroyWindow( frame );
    WinDestroyMsgQueue( hmq );
    WinTerminate( hab );
    return( passed == total ? 0 : 1 );
}
