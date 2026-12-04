/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wprootf.c - WPRootFolder: the object of a drive's root directory (X:\),
 * a folder like any other; wpclsQueryObjectFromPath gives a root directory
 * this class (wpfsys.c). The Reference gives it no methods of its own. The
 * code is Warpine's own.
 */
#define INCL_WINWORKPLACE
#include <os2.h>
#include "wprootf.ih"
