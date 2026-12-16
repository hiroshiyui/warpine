/* SPDX-License-Identifier: GPL-3.0-or-later
 * apps/common/syscolors.h - the session's system colours saved in the user
 * profile (ADR-0204 decision 5): application WrpPM:Colors, key Table,
 * SYSCLR_CSYSCOLORS LONGs from SYSCLR_SHADOWHILITEBGND up. Saved by
 * System Setup (apps/config), applied when a session starts by the
 * Workplace Shell's desktop (apps/wpshell). Warpine's own (unverified). */
#ifndef WRP_SYSCOLORS_H
#define WRP_SYSCOLORS_H

#define INCL_WIN
#include <os2.h>

#define WRP_COLORS_APP "WrpPM:Colors"
#define WRP_COLORS_KEY "Table"

/* Save the session's colours now. */
static inline BOOL wrp_save_colors( void )
{
    LONG table[SYSCLR_CSYSCOLORS];
    LONG i;
    for( i = 0; i < SYSCLR_CSYSCOLORS; i++ )
        table[i] = WinQuerySysColor( HWND_DESKTOP, SYSCLR_SHADOWHILITEBGND + i, 0 );
    return( PrfWriteProfileData( HINI_USERPROFILE, WRP_COLORS_APP, WRP_COLORS_KEY, table, sizeof( table ) ) );
}

/* Forget the saved colours. */
static inline BOOL wrp_forget_colors( void )
{
    return( PrfWriteProfileData( HINI_USERPROFILE, WRP_COLORS_APP, NULL, NULL, 0 ) );
}

/* Whether colours are saved, their table in table when it is not NULL. */
static inline BOOL wrp_saved_colors( LONG *table )
{
    LONG  buf[SYSCLR_CSYSCOLORS];
    ULONG cb = sizeof( buf );
    ULONG i;
    if( !PrfQueryProfileData( HINI_USERPROFILE, WRP_COLORS_APP, WRP_COLORS_KEY, buf, &cb ) || cb != sizeof( buf ) )
        return( FALSE );
    if( table ) for( i = 0; i < SYSCLR_CSYSCOLORS; i++ ) table[i] = buf[i];
    return( TRUE );
}

/* Apply the saved colours to the session: FALSE when none are saved. */
static inline BOOL wrp_apply_saved_colors( void )
{
    LONG table[SYSCLR_CSYSCOLORS];
    if( !wrp_saved_colors( table ) ) return( FALSE );
    return( WinSetSysColors( HWND_DESKTOP, 0, LCOLF_CONSECRGB, SYSCLR_SHADOWHILITEBGND, SYSCLR_CSYSCOLORS, table ) );
}

#endif
