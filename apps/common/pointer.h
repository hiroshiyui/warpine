/* SPDX-License-Identifier: GPL-3.0-or-later
 * apps/common/pointer.h - the pointer settings saved in the user profile
 * (ADR-0204 addendum 2026-12-18): application WrpPM:Pointer, key Values,
 * two LONGs: whether the buttons are swapped (SV_SWAPBUTTON) and the
 * double-click time in milliseconds (SV_DBLCLKTIME). Saved by System
 * Setup (apps/config); Warpine gives them to each program as it makes its
 * first message queue. Warpine's own (unverified). */
#ifndef WRP_POINTER_H
#define WRP_POINTER_H

#define INCL_WIN
#include <os2.h>

#define WRP_POINTER_APP "WrpPM:Pointer"
#define WRP_POINTER_KEY "Values"

/* The double-click times the settings take, milliseconds. */
#define WRP_DBLCLK_MIN 100
#define WRP_DBLCLK_MAX 5000

/* Set the pointer's settings for this program and save them for the ones
 * started afterwards. */
static inline BOOL wrp_save_pointer( BOOL swap, LONG dblclk_ms )
{
    LONG values[2];
    values[0] = swap ? 1 : 0;
    values[1] = dblclk_ms;
    if( !WinSetSysValue( HWND_DESKTOP, SV_SWAPBUTTON, values[0] )
        || !WinSetSysValue( HWND_DESKTOP, SV_DBLCLKTIME, values[1] ) ) return( FALSE );
    return( PrfWriteProfileData( HINI_USERPROFILE, WRP_POINTER_APP, WRP_POINTER_KEY, values, sizeof( values ) ) );
}

#endif
