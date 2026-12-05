/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wprootf.c - WPRootFolder: the object of a drive's root directory (X:\),
 * a folder like any other; wpclsQueryObjectFromPath gives a root directory
 * this class (wpfsys.c). The Reference gives it no methods of its own. It
 * shows the drive's icon (Breeze's drive-harddisk, ADR-0164) unless it was
 * given one. The code is Warpine's own.
 */
#define INCL_WINWORKPLACE
#include <os2.h>
#include "wprootf.ih"
#include "wpsint.h"

SOM_Scope HPOINTER SOMLINK wprf_wpQueryIcon( WPRootFolder *somSelf )
{
    HPOINTER own = wrp_wps_own_icon( (WPObject *)somSelf );
    return( own ? own : wrp_wps_library_icon( "drive-harddisk", SPTR_FOLDER ) );
}
