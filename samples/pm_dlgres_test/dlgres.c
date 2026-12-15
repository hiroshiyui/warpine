/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * dlgres.c - a resource DLL for pm_dlgres_test
 *
 * The DLL carries a dialog and the bitmap its SS_BITMAP control names
 * (dlgres.rc), both with the program's ids, so pm_dlgres_test can check
 * that a dialog loaded from the DLL takes its control's picture from the
 * DLL. One export keeps the linker happy.
 */
#include <os2.h>

unsigned long APIENTRY DlgResVersion( void )
{
    return 1;
}
