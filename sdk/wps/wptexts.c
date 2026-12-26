/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wptexts.c - what the classes show, in the user's language (ADR-0237).
 *
 * The texts are string resources of WPSCLS.DLL, which Warpine loads in the
 * first of the user's languages the DLL is translated into (ADR-0236). In
 * a program the classes are linked into (libwps.a) there are no such
 * resources: it shows the English texts of the list.
 */
#define INCL_DOSMODULEMGR
#define INCL_WINSHELLDATA
#define INCL_WIN
#include <os2.h>
#include <stdlib.h>
#include <string.h>
#include <wpobject.h>
#include "wpsint.h"

/* The longest text a string resource holds, in bytes. */
#define TEXT_MAX 255

static const struct { ULONG id; const char *english; } texts[] = {
#define WPS_TEXT( n, english ) { n, english },
#include "wptexts.def"
#undef WPS_TEXT
};
#define TEXTS ( sizeof( texts ) / sizeof( texts[0] ) )

PSZ wrp_wps_text( const char *english )
{
    static PSZ kept[TEXTS];   /* each once loaded; never given back */
    HMODULE    own;
    char       buf[TEXT_MAX + 1];
    PSZ        copy;
    LONG       len;
    size_t     i;
    if( !english ) return( NULL );
    for( i = 0; i < TEXTS && strcmp( texts[i].english, english ) != 0; i++ ) {}
    if( i == TEXTS ) return( (PSZ)english );
    if( kept[i] ) return( kept[i] );
    if( DosQueryModuleHandle( "WPSCLS", &own ) != NO_ERROR ) return( (PSZ)english );
    len = WinLoadString( NULLHANDLE, own, texts[i].id, sizeof( buf ), buf );
    if( len <= 0 || !( copy = malloc( (size_t)len + 1 ) ) ) return( (PSZ)english );
    memcpy( copy, buf, (size_t)len );
    copy[len] = '\0';
    kept[i] = copy;
    return( copy );
}
