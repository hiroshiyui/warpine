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
#define HMQW_USERDATA          0x00F3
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

/* HM_NOTIFY: what happened, and the numbers of the predefined push buttons
 * (HM_CONTROL's too). Warpine's help window has no history window and opens
 * no library by itself. */
#define OPEN_COVERPAGE           0x0001
#define OPEN_PAGE                0x0002
#define SWAP_PAGE                0x0003
#define OPEN_TOC                 0x0004
#define OPEN_INDEX               0x0005
#define OPEN_HISTORY             0x0006
#define OPEN_SEARCH_HIT_LIST     0x0007
#define OPEN_LIBRARY             0x0008
#define HELP_REQUESTED           0x0009
#define CONTROL_SELECTED         0x000B

#define CTRL_PREVIOUS_ID         1
#define CTRL_SEARCH_ID           2
#define CTRL_PRINT_ID            3
#define CTRL_INDEX_ID            4
#define CTRL_CONTENTS_ID         5
#define CTRL_BACK_ID             6
#define CTRL_FORWARD_ID          7
#define CTRL_TUTORIAL_ID         0x00FF
#define CTRL_USER_ID_BASE        257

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

/* What a program makes its own help text with (ADR-0254), when its window
 * is sent HM_QUERY_DDF_DATA. An HDDF is a number, not an address. */
typedef VOID *HDDF;

#define REFERENCE_BY_ID        0
#define REFERENCE_BY_RES       1

/* DdfBeginList: when the description begins on the next line, and the
 * space between the items. */
#define HMBT_NONE              1
#define HMBT_ALL               2
#define HMBT_FIT               3
#define HMLS_SINGLELINE        1
#define HMLS_DOUBLELINE        2

/* DdfBitmap. */
#define ART_LEFT               0x01
#define ART_RIGHT              0x02
#define ART_CENTER             0x04
#define ART_RUNIN              0x10

/* DdfSetColor: the colour as it is. */
#define CLR_UNCHANGED          (-6)

#define HMERR_DDF_MEMORY             0x3001
#define HMERR_DDF_ALIGN_TYPE         0x3002
#define HMERR_DDF_BACKCOLOR          0x3003
#define HMERR_DDF_FORECOLOR          0x3004
#define HMERR_DDF_FONTSTYLE          0x3005
#define HMERR_DDF_REFTYPE            0x3006
#define HMERR_DDF_LIST_UNCLOSED      0x3007
#define HMERR_DDF_LIST_UNINITIALIZED 0x3008
#define HMERR_DDF_LIST_BREAKTYPE     0x3009
#define HMERR_DDF_LIST_SPACING       0x300A
#define HMERR_DDF_HINSTANCE          0x300B
#define HMERR_DDF_EXCEED_MAX_LENGTH  0x300C
#define HMERR_DDF_EXCEED_MAX_INC     0x300D
#define HMERR_DDF_INVALID_DDF        0x300E
#define HMERR_DDF_FORMAT_TYPE        0x300F
#define HMERR_DDF_INVALID_PARM       0x3010
#define HMERR_DDF_INVALID_FONT       0x3011
#define HMERR_DDF_SEVERE             0x3012

HDDF    APIENTRY DdfInitialize(HWND hwndHelpInstance, ULONG cbBuffer, ULONG ulIncrement);
BOOL    APIENTRY DdfPara(HDDF hddf);
BOOL    APIENTRY DdfSetFormat(HDDF hddf, ULONG fFormatType);
BOOL    APIENTRY DdfSetTextAlign(HDDF hddf, ULONG fAlign);
BOOL    APIENTRY DdfSetColor(HDDF hddf, COLOR fBackColor, COLOR fForColor);
BOOL    APIENTRY DdfInform(HDDF hddf, PCSZ pszText, ULONG resInformNumber);
BOOL    APIENTRY DdfSetFontStyle(HDDF hddf, ULONG fFontStyle);
BOOL    APIENTRY DdfHyperText(HDDF hddf, PCSZ pszText, PCSZ pszReference, ULONG fReferenceType);
BOOL    APIENTRY DdfBeginList(HDDF hddf, ULONG ulWidthDT, ULONG fBreakType, ULONG fSpacing);
BOOL    APIENTRY DdfListItem(HDDF hddf, PCSZ pszTerm, PCSZ pszDescription);
BOOL    APIENTRY DdfEndList(HDDF hddf);
BOOL    APIENTRY DdfText(HDDF hddf, PCSZ pszText);
BOOL    APIENTRY DdfMetafile(HDDF hddf, HMF hmf, PRECTL prclRect);
BOOL    APIENTRY DdfSetFont(HDDF hddf, PCSZ pszFaceName, ULONG ulWidth, ULONG ulHeight);
BOOL    APIENTRY DdfBitmap(HDDF hddf, HBITMAP hbm, ULONG fAlign);

#pragma pack(pop)

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_OS2_PMHELP_H */
