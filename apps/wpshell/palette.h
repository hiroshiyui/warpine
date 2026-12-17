/* SPDX-License-Identifier: GPL-3.0-or-later */
/* palette.h - the Workplace Shell's Color Palette and Wallpaper Palette
 * (palette.c, ADR-0208) and the ids of their Apply to window (wpshell.rc). */
#ifndef WPSHELL_PALETTE_H
#define WPSHELL_PALETTE_H

#define ID_APPLYTO    300
#define IDD_AT_LIST   301
#define IDD_AT_TEXT   302
#define IDD_AT_APPLY  303

#ifndef RC_INVOKED
/* The palette (`wallpaper`: the Wallpaper Palette) opened, or brought to
 * the top when it is open; NULLHANDLE when it cannot be made. */
HWND palette_open( HAB hab, BOOL wallpaper );
#endif

#endif
