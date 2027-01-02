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

/* The errors of the calls that make a text. */
static void own_text(HWND instance)
{
    HDDF h = DdfInitialize(instance, 0, 0);
    HDDF none = (HDDF)1;
    PSZ nowhere = (PSZ)NOWHERE;
    RECTL empty = { 0, 0, 0, 0 };
    needs("a text", h != NULL);
    P(DdfInitialize, HMERR_DDF_HINSTANCE, "no such help instance", !DdfInitialize(client, 0, 0));
    P(DdfInitialize, HMERR_DDF_EXCEED_MAX_LENGTH, "a first length over 61440", !DdfInitialize(instance, 61441, 0));
    P(DdfInitialize, HMERR_DDF_EXCEED_MAX_INC, "an increment over 61440", !DdfInitialize(instance, 0, 61441));
    P(DdfText, HMERR_DDF_INVALID_DDF, "no such text", !DdfText(none, (PSZ)"x"));
    P(DdfText, HMERR_DDF_INVALID_PARM, "no string", !DdfText(h, nowhere));
    P(DdfPara, HMERR_DDF_INVALID_DDF, "no such text", !DdfPara(none));
    P(DdfSetFormat, HMERR_DDF_INVALID_DDF, "no such text", !DdfSetFormat(none, TRUE));
    P(DdfSetTextAlign, HMERR_DDF_INVALID_DDF, "no such text", !DdfSetTextAlign(none, TA_LEFT));
    P(DdfSetTextAlign, HMERR_DDF_ALIGN_TYPE, "no such alignment", !DdfSetTextAlign(h, 99));
    P(DdfSetColor, HMERR_DDF_INVALID_DDF, "no such text", !DdfSetColor(none, CLR_RED, CLR_BLUE));
    P(DdfSetColor, HMERR_DDF_BACKCOLOR, "no such background colour", !DdfSetColor(h, 99, CLR_BLUE));
    P(DdfSetColor, HMERR_DDF_FORECOLOR, "no such text colour", !DdfSetColor(h, CLR_RED, 99));
    P(DdfSetFontStyle, HMERR_DDF_INVALID_DDF, "no such text", !DdfSetFontStyle(none, FM_SEL_BOLD));
    P(DdfSetFontStyle, HMERR_DDF_FONTSTYLE, "no such style", !DdfSetFontStyle(h, 0x8000));
    P(DdfSetFont, HMERR_DDF_INVALID_DDF, "no such text", !DdfSetFont(none, (PSZ)"Courier", 10, 10));
    P(DdfSetFont, HMERR_DDF_INVALID_PARM, "no string", !DdfSetFont(h, nowhere, 10, 10));
    P(DdfInform, HMERR_DDF_INVALID_DDF, "no such text", !DdfInform(none, (PSZ)"x", 1));
    P(DdfInform, HMERR_DDF_INVALID_PARM, "the number 0", !DdfInform(h, (PSZ)"x", 0));
    P(DdfHyperText, HMERR_DDF_INVALID_DDF, "no such text", !DdfHyperText(none, (PSZ)"x", (PSZ)"1", REFERENCE_BY_RES));
    P(DdfHyperText, HMERR_DDF_REFTYPE, "no such kind of reference", !DdfHyperText(h, (PSZ)"x", (PSZ)"1", 99));
    P(DdfHyperText, HMERR_DDF_INVALID_PARM, "no string", !DdfHyperText(h, (PSZ)"x", nowhere, REFERENCE_BY_RES));
    P(DdfListItem, HMERR_DDF_LIST_UNINITIALIZED, "no list is open", !DdfListItem(h, (PSZ)"a", (PSZ)"b"));
    P(DdfEndList, HMERR_DDF_LIST_UNINITIALIZED, "no list is open", !DdfEndList(h));
    P(DdfBeginList, HMERR_DDF_INVALID_DDF, "no such text", !DdfBeginList(none, 10, HMBT_NONE, HMLS_SINGLELINE));
    P(DdfBeginList, HMERR_DDF_LIST_BREAKTYPE, "no such break type", !DdfBeginList(h, 10, 99, HMLS_SINGLELINE));
    P(DdfBeginList, HMERR_DDF_LIST_SPACING, "no such spacing", !DdfBeginList(h, 10, HMBT_NONE, 99));
    needs("a list", DdfBeginList(h, 10, HMBT_NONE, HMLS_SINGLELINE));
    P(DdfBeginList, HMERR_DDF_LIST_UNCLOSED, "a list is open", !DdfBeginList(h, 10, HMBT_NONE, HMLS_SINGLELINE));
    P(DdfListItem, HMERR_DDF_INVALID_DDF, "no such text", !DdfListItem(none, (PSZ)"a", (PSZ)"b"));
    P(DdfListItem, HMERR_DDF_INVALID_PARM, "no string", !DdfListItem(h, (PSZ)"a", nowhere));
    P(DdfEndList, HMERR_DDF_INVALID_DDF, "no such text", !DdfEndList(none));
    P(DdfBitmap, HMERR_DDF_INVALID_DDF, "no such text", !DdfBitmap(none, NULLHANDLE, ART_LEFT));
    P(DdfBitmap, HMERR_DDF_ALIGN_TYPE, "no such alignment", !DdfBitmap(h, NULLHANDLE, 0));
    P(DdfBitmap, HMERR_DDF_INVALID_PARM, "no such bitmap", !DdfBitmap(h, NULLHANDLE, ART_LEFT));
    P(DdfMetafile, HMERR_DDF_INVALID_DDF, "no such text", !DdfMetafile(none, NULLHANDLE, NULL));
    P(DdfMetafile, HMERR_DDF_INVALID_PARM, "an empty rectangle", !DdfMetafile(h, NULLHANDLE, &empty));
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
    own_text(instance);
    WinDestroyHelpInstance(instance);
}
