/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpprint.c - printing a plain text file (round nine S4) and a metafile
 * (ADR-0212 step 4): the code behind WPFileSystem's wpPrintPlainTextFile
 * and wpPrintMetaFile, and the pop-up menu's Print item.
 * The code is Warpine's own, from the Workplace Shell Programming
 * Reference's descriptions (wpPrintObject, wpPrintPlainTextFile: a
 * PRINTDEST holds DevOpenDC's parameters) and the Presentation Manager
 * Reference's DevOpenDC / DevEscape.
 *
 * The file's lines are drawn in the presentation space's default font,
 * MARGIN pels from each edge of the page, a tab moving to the next column
 * of TAB_WIDTH, a line longer than the page wrapped, a form feed starting
 * a new page; the document is named after the object's title. Without a
 * printer named by the program, the menu's Print uses Warpine's PDF
 * printer (queue "PDF", ADR-0202), whose jobs become PDF files in
 * C:\SPOOL. The layout is Warpine's own (unverified).
 *
 * A metafile (Warpine's stored form, GpiSaveMetaFile's) is played on one
 * page as it was recorded, pel for pel from the page's bottom left: its
 * own page is the PDF printer's size.
 */
#define INCL_WINWORKPLACE
#include <os2.h>
#include <stdlib.h>
#include <string.h>
#include <wpobject.h>
#include "wpsint.h"

/* The largest file printed (Warpine's own). */
#define PRINT_MAX  ( 4UL * 1024 * 1024 )
/* Pels between the text and each edge of the page: half an inch at the
 * PDF printer's 96 dpi. */
#define MARGIN     48
/* A tab's columns, and the most characters a printed line holds. */
#define TAB_WIDTH  8
#define LINE_MAX   512
/* A font's sizes when it gives none. */
#define LINE_PELS  16
#define CHAR_PELS  8

/* Whether DevOpenDC's type `type` is a printer's: a job goes to no other
 * device context (a metafile one would be opened, take no document, and
 * leave its metafile behind; code review 2026-12-19). */
static BOOL printer_type( LONG type )
{
    return( type == OD_QUEUED || type == OD_DIRECT );
}

void wrp_wps_default_printer( PRINTDEST *pd, DEVOPENSTRUC *dop )
{
    memset( dop, 0, sizeof( *dop ) );
    dop->pszLogAddress = (PSZ)WRP_WPS_PDF_QUEUE;
    dop->pszDriverName = (PSZ)WRP_WPS_PDF_QUEUE;
    memset( pd, 0, sizeof( *pd ) );
    pd->cb = sizeof( *pd );
    pd->lType = OD_QUEUED;
    pd->pszToken = (PSZ)"*";
    /* pszLogAddress and pszDriverName. */
    pd->lCount = 2;
    pd->pdopData = (PDEVOPENDATA)dop;
    pd->pszPrinter = (PSZ)WRP_WPS_PDF_QUEUE;
}

/* The file at `path` read whole into memory the caller frees; NULL when it
 * cannot be read or is larger than PRINT_MAX. */
static char *read_file( const char *path, ULONG *len )
{
    HFILE       h;
    ULONG       action, got = 0;
    FILESTATUS3 fs;
    char       *text = NULL;
    if( DosOpen( (PSZ)path, &h, &action, 0, FILE_NORMAL, OPEN_ACTION_FAIL_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                 OPEN_ACCESS_READONLY | OPEN_SHARE_DENYWRITE, NULL ) != NO_ERROR )
        return( NULL );
    if( DosQueryFileInfo( h, FIL_STANDARD, &fs, sizeof( fs ) ) == NO_ERROR && fs.cbFile <= PRINT_MAX
        && ( text = (char *)malloc( fs.cbFile + 1 ) ) != NULL ) {
        if( DosRead( h, text, fs.cbFile, &got ) != NO_ERROR || got != fs.cbFile ) { free( text ); text = NULL; }
        else *len = got;
    }
    DosClose( h );
    return( text );
}

/* A page being filled: where the next line goes, and whether a new page
 * must be started before it. */
struct page {
    HDC   hdc;
    HPS   hps;
    LONG  top, line, rows, row;
    BOOL  next_frame;
};

static void put_line( struct page *p, const char *s, LONG n )
{
    POINTL at;
    if( p->next_frame ) {
        DevEscape( p->hdc, DEVESC_NEWFRAME, 0, NULL, NULL, NULL );
        p->next_frame = FALSE;
        p->row = 0;
    }
    at.x = MARGIN;
    at.y = p->top - p->row * p->line;
    if( n > 0 ) GpiCharStringAt( p->hps, &at, n, (PCH)s );
    if( ++p->row >= p->rows ) p->next_frame = TRUE;
}

BOOL wrp_wps_print_text( PPRINTDEST pd, const char *path, const char *title )
{
    HAB         hab = WinQueryAnchorBlock( HWND_DESKTOP );
    SIZEL       sizl = { 0, 0 };
    LONG        caps[2], cw, cols, out = 0, n = 0;
    FONTMETRICS fm;
    struct page p;
    char        line[LINE_MAX];
    char       *text;
    ULONG       len = 0, i;
    BOOL        ok;
    if( !pd || !path || pd->cb < sizeof( PRINTDEST ) || !printer_type( pd->lType )
        || !( text = read_file( path, &len ) ) ) return( FALSE );
    memset( &p, 0, sizeof( p ) );
    p.hdc = DevOpenDC( hab, pd->lType, pd->pszToken, pd->lCount, pd->pdopData, NULLHANDLE );
    if( p.hdc == DEV_ERROR ) { free( text ); return( FALSE ); }
    if( !DevQueryCaps( p.hdc, CAPS_WIDTH, 2, caps ) || caps[0] <= 2 * MARGIN || caps[1] <= 2 * MARGIN
        || !( p.hps = GpiCreatePS( hab, p.hdc, &sizl, PU_PELS | GPIA_ASSOC ) ) ) {
        DevCloseDC( p.hdc );
        free( text );
        return( FALSE );
    }
    memset( &fm, 0, sizeof( fm ) );
    GpiQueryFontMetrics( p.hps, sizeof( fm ), &fm );
    p.line = fm.lMaxBaselineExt > 0 ? fm.lMaxBaselineExt : LINE_PELS;
    cw = fm.lAveCharWidth > 0 ? fm.lAveCharWidth : CHAR_PELS;
    cols = ( caps[0] - 2 * MARGIN ) / cw;
    if( cols < 1 ) cols = 1;
    if( cols > LINE_MAX ) cols = LINE_MAX;
    p.rows = ( caps[1] - 2 * MARGIN ) / p.line;
    if( p.rows < 1 ) p.rows = 1;
    p.top = caps[1] - MARGIN - ( fm.lMaxAscender > 0 ? fm.lMaxAscender : p.line );
    ok = DevEscape( p.hdc, DEVESC_STARTDOC, (LONG)strlen( title ? title : "" ), (PBYTE)( title ? title : "" ), NULL, NULL )
         == DEV_OK;
    for( i = 0; ok && i < len; i++ ) {
        char c = text[i];
        if( c == '\r' ) continue;
        if( c == '\n' ) { put_line( &p, line, n ); n = 0; continue; }
        if( c == '\f' ) {
            if( n ) put_line( &p, line, n );
            n = 0;
            p.next_frame = TRUE;
            continue;
        }
        if( c == '\t' ) {
            do line[n++] = ' ';
            while( n % TAB_WIDTH && n < cols );
        } else {
            line[n++] = c;
        }
        /* A line wider than the page goes on in the next. */
        if( n >= cols ) { put_line( &p, line, n ); n = 0; }
    }
    if( ok && n ) put_line( &p, line, n );
    if( ok ) ok = DevEscape( p.hdc, DEVESC_ENDDOC, 0, NULL, &out, NULL ) == DEV_OK;
    GpiAssociate( p.hps, NULLHANDLE );
    GpiDestroyPS( p.hps );
    DevCloseDC( p.hdc );
    free( text );
    return( ok );
}

BOOL wrp_wps_print_metafile( PPRINTDEST pd, const char *path, const char *title )
{
    HAB   hab = WinQueryAnchorBlock( HWND_DESKTOP );
    SIZEL sizl = { 0, 0 };
    LONG  out = 0;
    HMF   hmf;
    HDC   hdc;
    HPS   hps;
    BOOL  ok;
    if( !pd || !path || pd->cb < sizeof( PRINTDEST ) || !printer_type( pd->lType ) ) return( FALSE );
    /* A file that is no metafile of Warpine's prints nothing. */
    if( !( hmf = GpiLoadMetaFile( hab, (PSZ)path ) ) ) return( FALSE );
    hdc = DevOpenDC( hab, pd->lType, pd->pszToken, pd->lCount, pd->pdopData, NULLHANDLE );
    if( hdc == DEV_ERROR ) { GpiDeleteMetaFile( hmf ); return( FALSE ); }
    if( !( hps = GpiCreatePS( hab, hdc, &sizl, PU_PELS | GPIA_ASSOC ) ) ) {
        DevCloseDC( hdc );
        GpiDeleteMetaFile( hmf );
        return( FALSE );
    }
    ok = DevEscape( hdc, DEVESC_STARTDOC, (LONG)strlen( title ? title : "" ), (PBYTE)( title ? title : "" ), NULL, NULL )
         == DEV_OK;
    if( ok ) ok = GpiPlayMetaFile( hps, hmf, 0, NULL, NULL, 0, NULL ) == GPI_OK;
    if( ok ) ok = DevEscape( hdc, DEVESC_ENDDOC, 0, NULL, &out, NULL ) == DEV_OK;
    else DevEscape( hdc, DEVESC_ABORTDOC, 0, NULL, NULL, NULL );
    GpiAssociate( hps, NULLHANDLE );
    GpiDestroyPS( hps );
    DevCloseDC( hdc );
    GpiDeleteMetaFile( hmf );
    return( ok );
}
