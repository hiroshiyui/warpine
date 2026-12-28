/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * stand_in.c - a DLL to link with, never to run with: what the programs
 * of this folder import from modules, or calls of modules, Warpine lacks
 * (we.mk). It is left in a folder of its own, where no program finds it.
 */
#include <os2.h>

ULONG APIENTRY STAND_IN( ULONG ulFirst )
{
    return ulFirst;
}
