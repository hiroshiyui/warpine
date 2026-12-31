/* SPDX-License-Identifier: GPL-3.0-or-later */
/* os2/pmhelp.h - the Help Manager (HELPMGR) (ADR-0100), declared from
 * IBM's PM Programming Reference. Included by pm.h. */
#ifndef WARPINE_OS2_PMHELP_H
#define WARPINE_OS2_PMHELP_H

#ifdef __cplusplus
extern "C" {
#endif

#pragma pack(push, 2)

#define HM_MSG_BASE            0x0220
#define HM_DISMISS_WINDOW      0x0221
#define HM_DISPLAY_HELP        0x0222
#define HM_EXT_HELP            0x0223
#define HM_SET_ACTIVE_WINDOW   0x0224
#define HM_LOAD_HELP_TABLE     0x0225
#define HM_CREATE_HELP_TABLE   0x0226
#define HM_SET_HELP_WINDOW_TITLE 0x0227
#define HM_SET_SHOW_PANEL_ID   0x0228
#define HM_REPLACE_HELP_FOR_HELP 0x0229
#define HM_REPLACE_USING_HELP  HM_REPLACE_HELP_FOR_HELP
#define HM_HELP_INDEX          0x022A
#define HM_HELP_CONTENTS       0x022B
#define HM_KEYS_HELP           0x022C
#define HM_SET_HELP_LIBRARY_NAME 0x022D
#define HM_SET_OBJCOM_WINDOW   0x0238
#define HM_UPDATE_OBJCOM_WINDOW_CHAIN 0x0239
#define HM_QUERY_DDF_DATA      0x023A
#define HM_INVALIDATE_DDF_DATA 0x023B
#define HM_QUERY               0x023C
#define HM_SET_COVERPAGE_SIZE  0x023D
#define HM_SET_USERDATA        0x0243
#define HM_CONTROL             0x0244
#define HM_GENERAL_HELP        HM_EXT_HELP

/* HELPINIT's fShowPanelId and HM_SET_SHOW_PANEL_ID. */
#define CMIC_HIDE_PANEL_ID     0
#define CMIC_SHOW_PANEL_ID     1
#define CMIC_TOGGLE_PANEL_ID   2

/* HM_QUERY: the window asked for, and how HMQW_VIEWPORT names a panel. */
#define HMQW_COVERPAGE         1
#define HMQW_INDEX             2
#define HMQW_TOC               3
#define HMQW_SEARCH            4
#define HMQW_VIEWPAGES         5
#define HMQW_LIBRARY           6
#define HMQW_VIEWPORT          7
#define HMQW_OBJCOM_WINDOW     8
#define HMQW_INSTANCE          9
#define HMQW_ACTIVEVIEWPORT    10
#define HMQW_GROUP_VIEWPORT    0x00F1
#define HMQW_RES_VIEWPORT      0x00F2
#define HMQVP_NUMBER           1
#define HMQVP_NAME             2
#define HMQVP_GROUP            3

/* What the Help Manager sends the application's active window. */
#define HM_ERROR                 0x022E
#define HM_HELPSUBITEM_NOT_FOUND 0x022F
#define HM_QUERY_KEYS_HELP       0x0230
#define HM_TUTORIAL              0x0231
#define HM_EXT_HELP_UNDEFINED    0x0232
#define HM_GENERAL_HELP_UNDEFINED HM_EXT_HELP_UNDEFINED
#define HM_ACTIONBAR_COMMAND     0x0233
#define HM_INFORM                0x0234
#define HM_NOTIFY                0x0242

/* HM_HELPSUBITEM_NOT_FOUND's context (mp1) and the HK_HELP modes. */
#define HLPM_FRAME   (-1)
#define HLPM_WINDOW  (-2)
#define HLPM_MENU    (-3)

/* What a help instance answers when it cannot show a panel. */
#define HMERR_HELPTABLE_UNDEFINE       0x00001009L
#define HMERR_HELP_INSTANCE_UNDEFINE   0x0000100aL
#define HMERR_HELPITEM_NOT_FOUND       0x0000100bL
#define HMERR_INVALID_HELPSUBITEM_SIZE 0x0000100cL
#define HMERR_INDEX_NOT_FOUND          0x00002001L
#define HMERR_CONTENT_NOT_FOUND        0x00002002L
#define HMERR_OPEN_LIB_FILE    0x00002003L
#define HMERR_INVALID_LIB_FILE 0x00002006L
#define HMERR_NO_MEMORY        0x00002007L
#define HMERR_PANEL_NOT_FOUND  0x00002010L

/* A help subtable is an array of USHORTs (its size, then pairs). */
typedef USHORT HELPSUBTABLE, *PHELPSUBTABLE;

typedef struct _HELPTABLE {
    USHORT        idAppWindow;
    PHELPSUBTABLE phstHelpSubTable;
    USHORT        idExtPanel;
} HELPTABLE, *PHELPTABLE;

typedef struct _HELPINIT {
    ULONG      cb;
    ULONG      ulReturnCode;
    PSZ        pszTutorialName;
    PHELPTABLE phtHelpTable;
    HMODULE    hmodHelpTableModule;
    HMODULE    hmodAccelActionBarModule;
    ULONG      idAccelTable;
    ULONG      idActionBar;
    PSZ        pszHelpWindowTitle;
    ULONG      fShowPanelId;
    PSZ        pszHelpLibraryName;
} HELPINIT, *PHELPINIT;

HWND    APIENTRY WinCreateHelpInstance(HAB hab, PHELPINIT phinitHMInitStructure);
BOOL    APIENTRY WinDestroyHelpInstance(HWND hwndHelpInstance);
HWND    APIENTRY WinQueryHelpInstance(HWND hwndApp);
BOOL    APIENTRY WinAssociateHelpInstance(HWND hwndHelpInstance, HWND hwndApp);
BOOL    APIENTRY WinLoadHelpTable(HWND hwndHelpInstance, ULONG idHelpTable, HMODULE Module);
BOOL    APIENTRY WinCreateHelpTable(HWND hwndHelpInstance, PHELPTABLE phtHelpTable);

#pragma pack(pop)

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_OS2_PMHELP_H */
