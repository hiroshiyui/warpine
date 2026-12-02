/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wpdataf.c - WPDataFile and M_WPDataFile (ADR-0129): a data file's
 * object. The code is Warpine's own.
 */
#define INCL_WINWORKPLACE
#include <os2.h>
#include "wpdataf.ih"
#include "wpsint.h"

/* The title the Reference gives the class's template. */
SOM_Scope PSZ SOMLINK wpdfM_wpclsQueryTitle( M_WPDataFile *somSelf )
{
    (void)somSelf;
    return( "Data file" );
}

/* The help panel of data files in Warpine's WPHELP.HLP (ADR-0143). */
SOM_Scope ULONG SOMLINK wpdfM_wpclsQueryDefaultHelp( M_WPDataFile *somSelf, PULONG HelpPanelId, PSZ HelpLibrary )
{
    (void)somSelf;
    return( wrp_wps_class_help( WRP_WPS_HELP_DATAFILE, HelpPanelId, HelpLibrary ) );
}
