/* SPDX-License-Identifier: GPL-3.0-or-later */
/* help.c - the errors of the Help Manager's calls. */
#include <string.h>
#include "pm_errors.h"

#define NO_WINDOW ((HWND)0xDEAD)

/* What the calls on help instance `gone`, which is none, answer. */
static void no_instance(HWND gone)
{
    HELPTABLE table;
    memset(&table, 0, sizeof table);
    P(WinDestroyHelpInstance, PMERR_INVALID_HWND, "no such help instance", !WinDestroyHelpInstance(gone));
    P(WinAssociateHelpInstance, PMERR_INVALID_HWND, "no such help instance", !WinAssociateHelpInstance(gone, client));
    P(WinLoadHelpTable, PMERR_INVALID_HWND, "no such help instance", !WinLoadHelpTable(gone, 1, 0));
    P(WinCreateHelpTable, PMERR_INVALID_HWND, "no such help instance", !WinCreateHelpTable(gone, &table));
}

void help(void)
{
    HELPINIT init;
    HWND instance;
    memset(&init, 0, sizeof init);
    init.cb = sizeof init;
    instance = WinCreateHelpInstance(hab, &init);
    needs("a help instance", instance != NULLHANDLE);
    P(WinCreateHelpInstance, PMERR_INVALID_PARM, "no HELPINIT", WinCreateHelpInstance(hab, NULL) == NULLHANDLE);
    P(WinAssociateHelpInstance, PMERR_INVALID_HWND, "no such window", !WinAssociateHelpInstance(instance, NO_WINDOW));
    P(WinCreateHelpTable, PMERR_INVALID_PARM, "no table", !WinCreateHelpTable(instance, NULL));
    no_instance(client);
    WinDestroyHelpInstance(instance);
}
