/* SPDX-License-Identifier: GPL-3.0-or-later */
/* os2/im.h - the 32-bit input method calls of OS2IM.DLL, which the DBCS
 * editions of OS/2 have (ADR-0215 stage 4).
 *
 * Written from IBM's "OS/2 32 bit Input Method" specification (1996), the
 * values of the names from the Toolkit's os2im.h (doc/sources.md). Behind
 * them is Warpine's own input service (src/loader/im32.rs). The calls an
 * input method editor makes of the system are not here: an engine is
 * written with wrpime.h.
 *
 * Three kinds of program: one that knows nothing of this gets WM_CHAR; one
 * that says where and how the text being composed is shown; and one that
 * takes WM_IMEREQUEST itself instead of passing it to WinDefWindowProc,
 * shows the composition and gets the result by ImGetResultString.
 *
 * Every call answers 0, or an error code. A call that fills a buffer takes
 * its size and answers how much it filled; asked with the size 0, it
 * answers the size needed. Text is in the code page of the caller's message
 * queue, a string's end among its bytes. */
#ifndef WARPINE_OS2_IM_H
#define WARPINE_OS2_IM_H

#ifndef RC_INVOKED
#include <os2/pm.h>

#ifdef __cplusplus
extern "C" {
#endif

/* An input method instance: the state of the input method for the windows it
 * belongs to. */
typedef LHANDLE HIMI, *PHIMI;
#endif /* RC_INVOKED */

/* ── Messages ───────────────────────────────────────────────────────── */
/* To the window ImQueryDefaultIMWindow names: mp1 one of the IMC_*, mp2 as
 * the call it stands for takes it. The answer is that call's. */
#define WM_IMECONTROL 0x00C5
#define IMC_HIDESTATUSWINDOW          1
#define IMC_QUERYCANDIDATEPOS         2
#define IMC_QUERYCONVERSIONANGLE      3
#define IMC_QUERYCONVERSIONFONT       4
#define IMC_QUERYCONVERSIONFONTSIZE   5
#define IMC_QUERYCONVERSIONWINDOWPOS  6
#define IMC_QUERYIMMODE               7
#define IMC_QUERYSTATUSWINDOWPOS      8
#define IMC_QUERYSTATUSWINDOWSIZE     9
#define IMC_SHOWSTATUSWINDOW         10
#define IMC_SETCANDIDATEPOS          11
#define IMC_SETCONVERSIONANGLE       12
#define IMC_SETCONVERSIONFONT        13
#define IMC_SETCONVERSIONFONTSIZE    14
#define IMC_SETCONVERSIONWINDOWPOS   15
#define IMC_SETIMMODE                16
#define IMC_SETSTATUSWINDOWPOS       17

/* Sent to the window with the focus: mp1 one of the IMR_*, mp2 what of it
 * changed (IMR_INSTANCEACTIVATE: TRUE or FALSE in the high word;
 * IMR_IMECHANGE: the input method's number). TRUE for one that was used.
 * WinDefWindowProc shows the composition and the candidates and turns the
 * result into WM_CHAR. */
#define WM_IMEREQUEST 0x00C6
#define IMR_INSTANCEACTIVATE 1
#define   IMR_IA_STATUS                 0x00000001
#define   IMR_IA_CONVERSION             0x00000002
#define   IMR_IA_CANDIDATE              0x00000004
#define   IMR_IA_INFOMSG                0x00000008
#define   IMR_IA_REGWORD                0x00000010
#define IMR_STATUS           2
#define   IMR_STATUS_SHOW               0x00000001
#define   IMR_STATUS_HIDE               0x00000002
#define   IMR_STATUS_INPUTMODE          0x00000004
#define   IMR_STATUS_CONVERSIONMODE     0x00000008
#define   IMR_STATUS_STATUSPOS          0x00000010
#define   IMR_STATUS_STRING             0x00000020
#define   IMR_STATUS_STRINGATTR         0x00000040
#define   IMR_STATUS_CURSORPOS          0x00000080
#define   IMR_STATUS_CURSORATTR         0x00000100
#define IMR_CONVRESULT       3
#define   IMR_CONV_CONVERSIONSTRING     0x00000001
#define   IMR_CONV_CONVERSIONATTR       0x00000002
#define   IMR_CONV_CONVERSIONCLAUSE     0x00000004
#define   IMR_CONV_READINGSTRING        0x00000008
#define   IMR_CONV_READINGATTR          0x00000010
#define   IMR_CONV_READINGCLAUSE        0x00000020
#define   IMR_CONV_CURSORPOS            0x00000040
#define   IMR_CONV_CURSORATTR           0x00000080
#define   IMR_CONV_CHANGESTART          0x00000100
#define   IMR_CONV_INSERTCHAR           0x00000200
#define   IMR_CONV_NOMOVECARET          0x00000400
#define   IMR_CONV_CONVERSIONFONT       0x00000800
#define   IMR_CONV_CONVERSIONPOS        0x00001000
#define   IMR_RESULT_RESULTSTRING       0x00010000
#define   IMR_RESULT_RESULTATTR         0x00020000
#define   IMR_RESULT_RESULTCLAUSE       0x00040000
#define   IMR_RESULT_READINGSTRING      0x00080000
#define   IMR_RESULT_READINGATTR        0x00100000
#define   IMR_RESULT_READINGCLAUSE      0x00200000
#define IMR_CANDIDATE        4
#define   IMR_CANDIDATE_SHOW            0x00000001
#define   IMR_CANDIDATE_HIDE            0x00000002
#define   IMR_CANDIDATE_CHANGE          0x00000004
#define   IMR_CANDIDATE_CANDIDATEPOS    0x00000008
#define   IMR_CANDIDATE_SELECT          0x00000010
#define IMR_INFOMSG          5
#define   IMR_INFOMSG_ERRLEVEL          0x00000001
#define   IMR_INFOMSG_ERRINDEX          0x00000002
#define   IMR_INFOMSG_ERRSTR            0x00000004
#define   IMR_INFOMSG_ERRTITLE          0x00000008
#define   IMR_INFOMSG_PRIVATE           0x00000010
#define IMR_REGWORD          6
#define IMR_IMECHANGE        7
#define IMR_OTHERINFO        8
#define IMR_CONFIG           9
#define IMR_DICTIONARY      10

/* Sent to the window with the focus: mp1 one of the IMN_*. */
#define WM_IMENOTIFY 0x00C7
#define IMN_STARTCONVERSION  1
#define IMN_ENDCONVERSION    2
#define IMN_CONVERSIONFULL   3
#define IMN_IMECHANGED       4

/* ── Modes ──────────────────────────────────────────────────────────── */
/* The input mode. Warpine's own use of it: whether the input method is on
 * (IMI_IM_IME_ON) and may be used at all (not IMI_IM_IME_DISABLE); the
 * other bits are kept for the program, the engine has its own modes. */
#define IMI_IM_NLS_ALPHANUMERIC      0x00000000
#define IMI_IM_NLS_HIRAGANA          0x00000001
#define IMI_IM_NLS_TAIWAN            0x00000001
#define IMI_IM_NLS_PRC               0x00000001
#define IMI_IM_NLS_HANGEUL           0x00000001
#define IMI_IM_NLS_KATAKANA          0x00000003
#define IMI_IM_NLS                   0x0000001F
#define IMI_IM_WIDTH_HALF            0x00000000
#define IMI_IM_WIDTH_FULL            0x00000020
#define IMI_IM_ROMAJI_OFF            0x00000000
#define IMI_IM_ROMAJI_ON             0x00000040
#define IMI_IM_SYSTEMROMAJI_ENABLE   0x00000000
#define IMI_IM_SYSTEMROMAJI_DISABLE  0x00000080
#define IMI_IM_IME_OFF               0x00000000
#define IMI_IM_IME_ON                0x00000100
#define IMI_IM_IME_ENABLE            0x00000000
#define IMI_IM_IME_DISABLE           0x00000200
#define IMI_IM_IME_SOFTKBD_OFF       0x00000000
#define IMI_IM_IME_SOFTKBD_ON        0x00000400
#define IMI_IM_IME_CSYMBOL_OFF       0x00000000
#define IMI_IM_IME_CSYMBOL_ON        0x00000800
#define IMI_IM_2NDCONV_OFF           0x00000000
#define IMI_IM_2NDCONV               0x00001000
/* The conversion mode, kept for the program. */
#define IMI_CM_NONE                  0x00000000
#define IMI_CM_PLURALCLAUSE          0x00000001
#define IMI_CM_SINGLE                0x00000002
#define IMI_CM_AUTOMATIC             0x00000004
#define IMI_CM_PREDICT               0x00000008

/* ── The text being composed, and the candidates ────────────────────── */
/* An attribute for each byte of a string. */
#define CP_ATTR_INPUT                0
#define CP_ATTR_TARGET_CONVERTED     1
#define CP_ATTR_CONVERTED            2
#define CP_ATTR_TARGET_NOTCONVERTED  3
#define CP_ATTR_INPUT_ERROR          4
#define CP_CURSORATTR_INSERT         0x00000001
#define CP_CURSORATTR_INVISIBLE      0x00000002
/* CANDIDATELISTHEADER.ulStyle. */
#define CLS_UNKNOWN  0
#define CLS_READING  1
#define CLS_CODE     2
#define CLS_MEANING  3
#define CLS_RADICAL  4
#define CLS_STROKES  5
/* The index that asks ImQueryCandidateList how many lists there are. */
#define IM_CANDIDATELISTS 0xFFFFFFFF
/* CANDIDATEPOS.ulStyle. */
#define CPS_CANDIDATEPOS  1
#define CPS_EXCLUDE       2
/* CONVERSIONPOS.ulStyle. */
#define CPS_DEFAULT       0x00000000
#define CPS_FORCE         0x00000001
#define CPS_POINT         0x00000002
#define CPS_RECT          0x00000004
/* ImSetConversionString. */
#define IME_SCS_STRING      9
#define IME_SCS_ATTRIBUTE   18
#define IME_SCS_CLAUSEINFO  36
/* ImConvertString. */
#define CNV_NORMAL   1
#define CNV_REVERSE  2
#define CNV_READLEN  3
/* ImRequestIME: the action, and of REQ_CONVERSIONSTRING the index. */
#define REQ_CHANGECANDIDATELIST    1
#define REQ_HIDECANDIDATE          2
#define REQ_CONVERSIONSTRING       3
#define REQ_SHOWCANDIDATE          4
#define REQ_SELECTCANDIDATE        5
#define REQ_SETCANDIDATEPAGESIZE   6
#define REQ_SETCANDIDATEPAGESTART  7
#define CNV_CANCEL    1
#define CNV_COMPLETE  2
#define CNV_CONVERT   3
#define CNV_REVERT    4

/* ── Other values ───────────────────────────────────────────────────── */
#define SSW_HIDE  0
#define SSW_SHOW  1
#define MQP_INSTANCE_PERFRAME  0x00000000
#define MQP_INSTANCE_PERMQ     0x00000001
/* ImQueryIMEProperty. */
#define QIP_PROPERTY        1
#define QIP_INPUTMODE       2
#define QIP_CONVERSIONMODE  3
#define QIP_UI              4
#define QIP_SETCONVSTR      5
#define QIP_SELECT          6
#define PRP_SPECIALUI       0x00000001
#define PRP_UNICODE         0x00000002
#define PRP_FORCEPOSITION   0x00000004
#define UIC_270             1
#define UIC_ANGLE90         2
#define UIC_ANGLEANY        4
#define SCSC_CONVSTR        0x00000001
#define SCSC_MAKEREAD       0x00000002
#define SLC_INPUTMODE       0x00000001
#define SLC_CONVERSIONMODE  0x00000002
/* ImSetCurrentIME, ImSetIMEListOrder. */
#define SCI_NOIME      1
#define SCI_NEXT       2
#define SCI_PREVIOUS   3
#define SCI_SETBYID    4
#define SLO_TOP        1
#define SLO_BOTTOM     2
#define SLO_SETAFTER   3
#define SLO_SETBEFORE  4
#define SLO_ROTATE     5
/* ImShowIMEDlg. */
#define IME_DLG_CONFIG      1
#define IME_DLG_REGWORD     2
#define IME_DLG_DICTIONARY  3
#define IME_DLG_VERSION     4
/* ImQueryInfoMsg. */
#define IM_ERRLEVEL_NONE         0
#define IM_ERRLEVEL_INFORMATION  1
#define IM_ERRLEVEL_WARNING      2
#define IM_ERRLEVEL_ERROR        3
#define IM_ERRLEVEL_FATAL        4
#define IM_ERRLEVEL_HELP         5
#define IMENAMESIZE 32

#ifndef RC_INVOKED
/* ── Structures ─────────────────────────────────────────────────────── */
/* A list of candidates: aulOffset has ulCount offsets from the structure's
 * start, each of a string with its NUL; ulSize counts it all. */
typedef struct _CANDIDATELISTHEADER {
    ULONG ulSize;
    ULONG ulStyle;
    ULONG ulCount;
    ULONG ulSelection;
    ULONG ulPageStart;
    ULONG ulPageSize;
    ULONG ulTitleLen;
    ULONG ulTitleOffset;
    ULONG aulOffset[1];
} CANDIDATELISTHEADER, *PCANDIDATELISTHEADER;
/* Points and rectangles are in the coordinates of the window with the
 * focus. */
typedef struct _CANDIDATEPOS {
    ULONG  ulIndex;
    ULONG  ulStyle;
    POINTL ptCurrentPos;
    RECTL  rcArea;
} CANDIDATEPOS, *PCANDIDATEPOS;
typedef struct _CONVERSIONPOS {
    ULONG  ulStyle;
    POINTL ptCurrentPos;
    RECTL  rcArea;
} CONVERSIONPOS, *PCONVERSIONPOS;
typedef struct _IMMODE {
    ULONG ulInputMode;
    ULONG ulConversionMode;
} IMMODE, *PIMMODE;
typedef struct _IMEINFOHEADER {
    ULONG cbSize;
    CHAR  szIMEName[IMENAMESIZE];
    ULONG ulCodePageCount;
    ULONG offsetCodePage;
    ULONG ulDescriptionLen;
    ULONG offsetDescription;
    ULONG ulFlag;
} IMEINFOHEADER, *PIMEINFOHEADER;
typedef struct _WORDTYPE {
    ULONG ulType;
    CHAR  szDescription[32];
} WORDTYPE, *PWORDTYPE;
typedef struct _REGISTERWORDHEADER {
    ULONG cbSize;
    ULONG ulLengthReading;
    ULONG ulOffsetReading;
    ULONG ulLengthWord;
    ULONG ulOffsetWord;
} REGISTERWORDHEADER, *PREGISTERWORDHEADER;
typedef ULONG (EXPENTRY *PFNREGISTERWORDENUM)(PSZ pszReading, ULONG ulType, PSZ pszRegister, PVOID pData);

/* ── Instances ──────────────────────────────────────────────────────── */
/* Every window has one: its frame's, or its message queue's
 * (ImSetMsgQueueProperty), until ImAssociateInstance gives it another, or
 * NULLHANDLE for none: no input method then. */
APIRET APIENTRY ImAssociateInstance(HWND hwnd, HIMI himi, PHIMI phimiPrev);
APIRET APIENTRY ImCreateInstance(PHIMI phimi);
APIRET APIENTRY ImDestroyInstance(HIMI himi);
APIRET APIENTRY ImGetInstance(HWND hwnd, PHIMI phimi);
APIRET APIENTRY ImReleaseInstance(HWND hwnd, HIMI himi);
APIRET APIENTRY ImQueryDefaultIMWindow(HWND hwnd, PHWND phwnd);
APIRET APIENTRY ImQueryMsgQueueProperty(HMQ hmq, PULONG pulFlag);
APIRET APIENTRY ImSetMsgQueueProperty(HMQ hmq, ULONG ulFlag);
APIRET APIENTRY ImIsIMEMessage(HWND hwndIm, ULONG msg, MPARAM mp1, MPARAM mp2, PBOOL pfResult);

/* ── Mode and appearance ────────────────────────────────────────────── */
APIRET APIENTRY ImQueryIMMode(HIMI himi, PULONG pulInputMode, PULONG pulConversionMode);
APIRET APIENTRY ImSetIMMode(HIMI himi, ULONG ulInputMode, ULONG ulConversionMode);
APIRET APIENTRY ImQueryConversionWindowPos(HIMI himi, PCONVERSIONPOS pConvPos);
APIRET APIENTRY ImSetConversionWindowPos(HIMI himi, PCONVERSIONPOS pConvPos);
APIRET APIENTRY ImQueryConversionFont(HIMI himi, PFATTRS pFontAttrs);
APIRET APIENTRY ImSetConversionFont(HIMI himi, PFATTRS pFontAttrs);
APIRET APIENTRY ImQueryConversionFontSize(HIMI himi, PSIZEF psizfxBox);
APIRET APIENTRY ImSetConversionFontSize(HIMI himi, PSIZEF psizfxBox);
APIRET APIENTRY ImQueryConversionAngle(HIMI himi, PGRADIENTL pgradlAngle);
APIRET APIENTRY ImSetConversionAngle(HIMI himi, PGRADIENTL pgradlAngle);
APIRET APIENTRY ImQueryCandidateWindowPos(HIMI himi, PCANDIDATEPOS pCandidatePos);
APIRET APIENTRY ImSetCandidateWindowPos(HIMI himi, PCANDIDATEPOS pCandidatePos);
APIRET APIENTRY ImQueryStatusWindowPos(HIMI himi, PPOINTL pptPos, PSIZEL pszlSize);
APIRET APIENTRY ImSetStatusWindowPos(HIMI himi, PPOINTL pptPos);
APIRET APIENTRY ImShowStatusWindow(HIMI himi, ULONG fShow);

/* ── What is composed ───────────────────────────────────────────────── */
/* ulIndex: one IMR_CONV_*, IMR_RESULT_*, IMR_STATUS_* or IMR_INFOMSG_*. */
APIRET APIENTRY ImGetConversionString(HIMI himi, ULONG ulIndex, PVOID pBuf, PULONG pulBufLen);
APIRET APIENTRY ImGetResultString(HIMI himi, ULONG ulIndex, PVOID pBuf, PULONG pulBufLen);
APIRET APIENTRY ImGetStatusString(HIMI himi, ULONG ulIndex, PVOID pBuf, PULONG pulBufLen);
APIRET APIENTRY ImQueryInfoMsg(HIMI himi, ULONG ulIndex, PVOID pBuf, PULONG pulBufLen);
APIRET APIENTRY ImQueryCandidateList(HIMI himi, ULONG ulIndex, PCANDIDATELISTHEADER pCandidateList, PULONG pulBufLen);
APIRET APIENTRY ImRequestIME(HIMI himi, ULONG ulAction, ULONG ulIndex, ULONG ulValue);

/* ── The input methods there are ────────────────────────────────────── */
APIRET APIENTRY ImQueryIMEList(ULONG ulCodepage, PULONG aImeId, PULONG pulCount);
APIRET APIENTRY ImQueryIMEInfo(ULONG ImeId, PIMEINFOHEADER pImeInfoHeader, PULONG pulBufLen);
APIRET APIENTRY ImQueryIMEProperty(HIMI himi, ULONG ulIndex, PULONG pulProp);
APIRET APIENTRY ImQueryIMEID(PSZ pszIMEName, PULONG pImeId);
APIRET APIENTRY ImQueryCurrentIME(HIMI himi, PULONG pImeId);
APIRET APIENTRY ImSetCurrentIME(HIMI himi, ULONG ulAction, ULONG ImeId);
APIRET APIENTRY ImQueryDefaultIME(ULONG ulCodepage, PULONG pImeId);
APIRET APIENTRY ImSetDefaultIME(ULONG ulCodepage, ULONG ImeId);
APIRET APIENTRY ImSetIMEListOrder(ULONG ulCodepage, ULONG ulAction, ULONG ImeIdTarget, ULONG ImeIdIndex);

/* ── What no engine of Warpine's offers: ERROR_NOT_SUPPORTED ────────── */
APIRET APIENTRY ImSetConversionString(HIMI himi, ULONG ulIndex, PVOID pConv, ULONG ulConvLen,
                                      PVOID pReading, ULONG ulReadingLen);
APIRET APIENTRY ImConvertString(HIMI himi, PSZ pSrc, PCANDIDATELISTHEADER pDst, PULONG pulBufLen, ULONG ulFlag);
APIRET APIENTRY ImEnumRegisterWord(HIMI himi, PFNREGISTERWORDENUM pfnEnumProc, PSZ pszReading, ULONG ulType,
                                   PSZ pszRegister, PVOID pData);
APIRET APIENTRY ImQueryRegisterWordType(HIMI himi, PULONG pulCount, PWORDTYPE pWordType);
APIRET APIENTRY ImRegisterWord(HIMI himi, PSZ pszReading, ULONG ulType, PSZ pszRegister);
APIRET APIENTRY ImDeregisterWord(HIMI himi, PSZ pszReading, ULONG ulType, PSZ pszDeregister);
APIRET APIENTRY ImShowIMEDlg(HIMI himi, ULONG ulDlgType, PREGISTERWORDHEADER pRegWord);
APIRET APIENTRY ImEscape(HIMI himi, ULONG ulEscape, PVOID pData);

#ifdef __cplusplus
}
#endif
#endif /* RC_INVOKED */
#endif /* WARPINE_OS2_IM_H */
