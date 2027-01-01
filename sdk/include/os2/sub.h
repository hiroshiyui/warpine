/* SPDX-License-Identifier: GPL-3.0-or-later */
/* os2/sub.h - the VIO, KBD and MOU subsystems (VIOCALLS, KBDCALLS,
 * MOUCALLS) for GCC and clang (ADR-0096).
 *
 * These calls use the Pascal convention: arguments pushed left to right,
 * so the last one is nearest the return address, and the callee removes
 * them. GCC and clang have no Pascal convention, so each call is declared
 * twice:
 *   - the import itself (_os2p_Name, linked as Name): stdcall, which also
 *     has the callee remove the arguments, with the arguments reversed so
 *     the stack is the same, every scalar widened to 32 bits;
 *   - an inline function with the documented name and argument order,
 *     linked under its own name (_os2i_Name) so it never shares a symbol
 *     with the import.
 * The structures are packed to 2 bytes, as the subsystems lay them out. */
#ifndef WARPINE_OS2_SUB_H
#define WARPINE_OS2_SUB_H

#include <os2/os2def.h>

#ifdef __cplusplus
extern "C" {
#endif

#define OS2_SUB_INLINE static __inline__ __attribute__((__always_inline__, __unused__))

/* One subsystem call: OS2_PASCAL_API(result, Name, (documented parameters),
 * (the same reversed and widened), (the documented names, reversed)).
 * The inline function gets its own symbol (_os2i_Name), so it never
 * shares one with the import (Name). */
#define OS2_PASCAL_API(ret, name, params, rparams, rargs) \
    OS2_PASCAL ret _os2p_##name rparams OS2_IMPORT(name); \
    OS2_SUB_INLINE ret name params OS2_IMPORT(_os2i_##name); \
    OS2_SUB_INLINE ret name params { return _os2p_##name rargs; }

#pragma pack(push, 2)

/* ── VIO ────────────────────────────────────────────────────────────── */

#define VGMT_OTHER         0x01
#define VGMT_GRAPHICS      0x02
#define VGMT_DISABLEBURST  0x04
#define ANSI_OFF  0
#define ANSI_ON   1

typedef struct _VIOMODEINFO {
    USHORT cb;
    UCHAR  fbType;
    UCHAR  color;
    USHORT col;
    USHORT row;
    USHORT hres;
    USHORT vres;
    UCHAR  fmt_ID;
    UCHAR  attrib;
    ULONG  buf_addr;
    ULONG  buf_length;
    ULONG  full_length;
    ULONG  partial_length;
    PCHAR  ext_data_addr;
} VIOMODEINFO, *PVIOMODEINFO;

typedef struct _VIOCURSORINFO {
    USHORT yStart;
    USHORT cEnd;
    USHORT cx;
    USHORT attr;   /* 0xFFFF hides the cursor */
} VIOCURSORINFO, *PVIOCURSORINFO;

/* Set cb to the bytes wanted; the call fills the whole fields within them
 * and sets cb to how many those are. cb 2 asks for the whole size, which
 * is more than this structure: the two lists EMAdaptersOFF and
 * EMDisplaysOFF are offsets of follow it. */
typedef struct _VIOCONFIGINFO {
    USHORT cb;
    USHORT adapter;
    USHORT display;
    ULONG  cbMemory;
    USHORT Configuration;
    USHORT VDHVersion;
    USHORT Flags;
    ULONG  HWBufferSize;
    ULONG  FullSaveSize;
    ULONG  PartSaveSize;
    USHORT EMAdaptersOFF;
    USHORT EMDisplaysOFF;
} VIOCONFIGINFO, *PVIOCONFIGINFO;

OS2_PASCAL_API(APIRET16, VioWrtTTY, (PCCH pch, USHORT cb, HVIO hvio),
               (ULONG hvio, ULONG cb, PCCH pch), (hvio, cb, pch))

OS2_PASCAL_API(APIRET16, VioGetCurPos, (PUSHORT pusRow, PUSHORT pusColumn, HVIO hvio),
               (ULONG hvio, PUSHORT pusColumn, PUSHORT pusRow), (hvio, pusColumn, pusRow))

OS2_PASCAL_API(APIRET16, VioSetCurPos, (USHORT usRow, USHORT usColumn, HVIO hvio),
               (ULONG hvio, ULONG usColumn, ULONG usRow), (hvio, usColumn, usRow))

OS2_PASCAL_API(APIRET16, VioGetMode, (PVIOMODEINFO pvioModeInfo, HVIO hvio),
               (ULONG hvio, PVIOMODEINFO pvioModeInfo), (hvio, pvioModeInfo))

OS2_PASCAL_API(APIRET16, VioSetMode, (PVIOMODEINFO pvioModeInfo, HVIO hvio),
               (ULONG hvio, PVIOMODEINFO pvioModeInfo), (hvio, pvioModeInfo))

OS2_PASCAL_API(APIRET16, VioScrollUp, (USHORT usTopRow, USHORT usLeftCol, USHORT usBotRow, USHORT usRightCol, USHORT cbLines, PBYTE pCell, HVIO hvio),
               (ULONG hvio, PBYTE pCell, ULONG cbLines, ULONG usRightCol, ULONG usBotRow, ULONG usLeftCol, ULONG usTopRow), (hvio, pCell, cbLines, usRightCol, usBotRow, usLeftCol, usTopRow))

OS2_PASCAL_API(APIRET16, VioScrollDn, (USHORT usTopRow, USHORT usLeftCol, USHORT usBotRow, USHORT usRightCol, USHORT cbLines, PBYTE pCell, HVIO hvio),
               (ULONG hvio, PBYTE pCell, ULONG cbLines, ULONG usRightCol, ULONG usBotRow, ULONG usLeftCol, ULONG usTopRow), (hvio, pCell, cbLines, usRightCol, usBotRow, usLeftCol, usTopRow))

OS2_PASCAL_API(APIRET16, VioWrtCellStr, (PCCH pchCellStr, USHORT cb, USHORT usRow, USHORT usColumn, HVIO hvio),
               (ULONG hvio, ULONG usColumn, ULONG usRow, ULONG cb, PCCH pchCellStr), (hvio, usColumn, usRow, cb, pchCellStr))

OS2_PASCAL_API(APIRET16, VioReadCellStr, (PCH pchCellStr, PUSHORT pcb, USHORT usRow, USHORT usColumn, HVIO hvio),
               (ULONG hvio, ULONG usColumn, ULONG usRow, PUSHORT pcb, PCH pchCellStr), (hvio, usColumn, usRow, pcb, pchCellStr))

OS2_PASCAL_API(APIRET16, VioWrtNAttr, (PBYTE pAttr, USHORT cb, USHORT usRow, USHORT usColumn, HVIO hvio),
               (ULONG hvio, ULONG usColumn, ULONG usRow, ULONG cb, PBYTE pAttr), (hvio, usColumn, usRow, cb, pAttr))

OS2_PASCAL_API(APIRET16, VioWrtNCell, (PBYTE pCell, USHORT cb, USHORT usRow, USHORT usColumn, HVIO hvio),
               (ULONG hvio, ULONG usColumn, ULONG usRow, ULONG cb, PBYTE pCell), (hvio, usColumn, usRow, cb, pCell))

OS2_PASCAL_API(APIRET16, VioWrtCharStrAtt, (PCCH pch, USHORT cb, USHORT usRow, USHORT usColumn, PBYTE pAttr, HVIO hvio),
               (ULONG hvio, PBYTE pAttr, ULONG usColumn, ULONG usRow, ULONG cb, PCCH pch), (hvio, pAttr, usColumn, usRow, cb, pch))

OS2_PASCAL_API(APIRET16, VioGetCurType, (PVIOCURSORINFO pvioCursorInfo, HVIO hvio),
               (ULONG hvio, PVIOCURSORINFO pvioCursorInfo), (hvio, pvioCursorInfo))

OS2_PASCAL_API(APIRET16, VioSetCurType, (PVIOCURSORINFO pvioCursorInfo, HVIO hvio),
               (ULONG hvio, PVIOCURSORINFO pvioCursorInfo), (hvio, pvioCursorInfo))

OS2_PASCAL_API(APIRET16, VioGetAnsi, (PUSHORT pfAnsi, HVIO hvio),
               (ULONG hvio, PUSHORT pfAnsi), (hvio, pfAnsi))

OS2_PASCAL_API(APIRET16, VioSetAnsi, (USHORT fAnsi, HVIO hvio),
               (ULONG hvio, ULONG fAnsi), (hvio, fAnsi))

OS2_PASCAL_API(APIRET16, VioGetBuf, (PULONG pLVB, PUSHORT pcbLVB, HVIO hvio),
               (ULONG hvio, PUSHORT pcbLVB, PULONG pLVB), (hvio, pcbLVB, pLVB))

/* The full-screen protocol. Warpine's screens are never switched away, so
 * the waits return only when another thread undoes them. */
#define VSRWI_SAVEANDREDRAW 0
#define VSRWI_REDRAW        1
#define VSRWN_SAVE          0
#define VSRWN_REDRAW        1
#define UNDOI_GETOWNER      0
#define UNDOI_RELEASEOWNER  1
#define UNDOK_ERRORCODE     0
#define UNDOK_TERMINATE     1
#define VMWR_POPUP          0
#define VMWN_POPUP          0

OS2_PASCAL_API(APIRET16, VioSavRedrawWait, (USHORT usRedrawInd, PUSHORT pNotifyType, USHORT usReserved),
               (ULONG usReserved, PUSHORT pNotifyType, ULONG usRedrawInd), (usReserved, pNotifyType, usRedrawInd))

OS2_PASCAL_API(APIRET16, VioSavRedrawUndo, (USHORT usOwnerInd, USHORT usKillInd, USHORT usReserved),
               (ULONG usReserved, ULONG usKillInd, ULONG usOwnerInd), (usReserved, usKillInd, usOwnerInd))

OS2_PASCAL_API(APIRET16, VioModeWait, (USHORT usReqType, PUSHORT pNotifyType, USHORT usReserved),
               (ULONG usReserved, PUSHORT pNotifyType, ULONG usReqType), (usReserved, pNotifyType, usReqType))

OS2_PASCAL_API(APIRET16, VioModeUndo, (USHORT usOwnerInd, USHORT usKillInd, USHORT usReserved),
               (ULONG usReserved, ULONG usKillInd, ULONG usOwnerInd), (usReserved, usKillInd, usOwnerInd))

/* VioGetPhysBuf: Warpine has no full-screen video memory; the call
 * returns ERROR_VIO_EXTENDED_SG. */
/* Four-byte packing, as Open Watcom's (12 bytes). */
#pragma pack(push, 4)
typedef struct _VIOPHYSBUF {
    PBYTE  pBuf;
    ULONG  cb;
    SEL    asel[1];
} VIOPHYSBUF, *PVIOPHYSBUF;
#pragma pack(pop)

OS2_PASCAL_API(APIRET16, VioGetPhysBuf, (PVIOPHYSBUF pvioPhysBuf, USHORT usReserved),
               (ULONG usReserved, PVIOPHYSBUF pvioPhysBuf), (usReserved, pvioPhysBuf))

OS2_PASCAL_API(APIRET16, VioShowBuf, (USHORT offLVB, USHORT cb, HVIO hvio),
               (ULONG hvio, ULONG cb, ULONG offLVB), (hvio, cb, offLVB))

OS2_PASCAL_API(APIRET16, VioSetCp, (USHORT usReserved, USHORT idCodePage, HVIO hvio),
               (ULONG hvio, ULONG idCodePage, ULONG usReserved), (hvio, idCodePage, usReserved))

OS2_PASCAL_API(APIRET16, VioGetConfig, (USHORT usConfigId, PVIOCONFIGINFO pvioin, HVIO hvio),
               (ULONG hvio, PVIOCONFIGINFO pvioin, ULONG usConfigId), (hvio, pvioin, usConfigId))

OS2_PASCAL_API(APIRET16, VioSetState, (PVOID pState, HVIO hvio),
               (ULONG hvio, PVOID pState), (hvio, pState))

OS2_PASCAL_API(APIRET16, VioCheckCharType, (PUSHORT pType, USHORT usRow, USHORT usColumn, HVIO hvio),
               (ULONG hvio, ULONG usColumn, ULONG usRow, PUSHORT pType), (hvio, usColumn, usRow, pType))

/* VioGetState / VioSetState requests (cb, type, ...). */
typedef struct _VIOPALSTATE {
    USHORT cb;
    USHORT type;
    USHORT iFirst;
    USHORT acolor[1];
} VIOPALSTATE, *PVIOPALSTATE;

typedef struct _VIOOVERSCAN {
    USHORT cb;
    USHORT type;
    USHORT color;
} VIOOVERSCAN, *PVIOOVERSCAN;

typedef struct _VIOINTENSITY {
    USHORT cb;
    USHORT type;
    USHORT fs;
} VIOINTENSITY, *PVIOINTENSITY;

OS2_PASCAL_API(APIRET16, VioWrtCharStr, (PCCH pch, USHORT cb, USHORT usRow, USHORT usColumn, HVIO hvio),
               (ULONG hvio, ULONG usColumn, ULONG usRow, ULONG cb, PCCH pch), (hvio, usColumn, usRow, cb, pch))

OS2_PASCAL_API(APIRET16, VioWrtNChar, (PCCH pch, USHORT cb, USHORT usRow, USHORT usColumn, HVIO hvio),
               (ULONG hvio, ULONG usColumn, ULONG usRow, ULONG cb, PCCH pch), (hvio, usColumn, usRow, cb, pch))

OS2_PASCAL_API(APIRET16, VioReadCharStr, (PCH pch, PUSHORT pcb, USHORT usRow, USHORT usColumn, HVIO hvio),
               (ULONG hvio, ULONG usColumn, ULONG usRow, PUSHORT pcb, PCH pch), (hvio, usColumn, usRow, pcb, pch))

OS2_PASCAL_API(APIRET16, VioScrollLf, (USHORT usTopRow, USHORT usLeftCol, USHORT usBotRow, USHORT usRightCol, USHORT cbCol, PBYTE pCell, HVIO hvio),
               (ULONG hvio, PBYTE pCell, ULONG cbCol, ULONG usRightCol, ULONG usBotRow, ULONG usLeftCol, ULONG usTopRow), (hvio, pCell, cbCol, usRightCol, usBotRow, usLeftCol, usTopRow))

OS2_PASCAL_API(APIRET16, VioScrollRt, (USHORT usTopRow, USHORT usLeftCol, USHORT usBotRow, USHORT usRightCol, USHORT cbCol, PBYTE pCell, HVIO hvio),
               (ULONG hvio, PBYTE pCell, ULONG cbCol, ULONG usRightCol, ULONG usBotRow, ULONG usLeftCol, ULONG usTopRow), (hvio, pCell, cbCol, usRightCol, usBotRow, usLeftCol, usTopRow))

OS2_PASCAL_API(APIRET16, VioGetCp, (USHORT usReserved, PUSHORT pIdCodePage, HVIO hvio),
               (ULONG hvio, PUSHORT pIdCodePage, ULONG usReserved), (hvio, pIdCodePage, usReserved))

OS2_PASCAL_API(APIRET16, VioPopUp, (PUSHORT pfWait, HVIO hvio),
               (ULONG hvio, PUSHORT pfWait), (hvio, pfWait))

OS2_PASCAL_API(APIRET16, VioEndPopUp, (HVIO hvio),
               (ULONG hvio), (hvio))

OS2_PASCAL_API(APIRET16, VioScrLock, (USHORT fWait, PUCHAR pfNotLocked, HVIO hvio),
               (ULONG hvio, PUCHAR pfNotLocked, ULONG fWait), (hvio, pfNotLocked, fWait))

OS2_PASCAL_API(APIRET16, VioScrUnLock, (HVIO hvio),
               (ULONG hvio), (hvio))

OS2_PASCAL_API(APIRET16, VioGetState, (PVOID pState, HVIO hvio),
               (ULONG hvio, PVOID pState), (hvio, pState))

OS2_PASCAL_API(APIRET16, VioPrtSc, (HVIO hvio),
               (ULONG hvio), (hvio))

OS2_PASCAL_API(APIRET16, VioPrtScToggle, (HVIO hvio),
               (ULONG hvio), (hvio))

/* VioGetFont / VioSetFont: the glyphs of the code page's 256 bytes, one
 * byte a row; Warpine has 8 x 16 cells only (others: ERROR_VIO_FONT), and
 * a program's font draws single-byte characters only. pbData is a 16:16
 * pointer: OS/2's tiling of a flat address, as OS2_FLAT_TO_16 makes it. */
#define VGFI_GETCURFONT 0
#define VGFI_GETROMFONT 1

#ifndef OS2_FLAT_TO_16
#define OS2_FLAT_TO_16(p) ((((ULONG)(p) >> 16) << 19) | (7UL << 16) | ((ULONG)(p) & 0xFFFFUL))
#endif

/* Packed, as Open Watcom's (14 bytes). */
#pragma pack(push, 1)
typedef struct _VIOFONTINFO {
    USHORT cb;
    USHORT type;
    USHORT cxCell;
    USHORT cyCell;
    ULONG  pbData;      /* PVOID16 */
    USHORT cbData;
} VIOFONTINFO, *PVIOFONTINFO;
#pragma pack(pop)

OS2_PASCAL_API(APIRET16, VioGetFont, (PVIOFONTINFO pviofi, HVIO hvio),
               (ULONG hvio, PVIOFONTINFO pviofi), (hvio, pviofi))

OS2_PASCAL_API(APIRET16, VioSetFont, (PVIOFONTINFO pviofi, HVIO hvio),
               (ULONG hvio, PVIOFONTINFO pviofi), (hvio, pviofi))

/* Advanced VIO (pmavio.h): VIO presentation spaces drawn into a window's
 * device context (WinOpenWindowDC). Only the VGA-compatible format, 0,
 * with one attribute byte; cells of 8 x 16 pels. */
typedef USHORT HVPS, *PHVPS;

OS2_PASCAL_API(APIRET16, VioCreatePS, (PHVPS phvps, SHORT sDepth, SHORT sWidth, SHORT sFormat, SHORT sAttrs, HVPS hvpsReserved),
               (ULONG hvpsReserved, LONG sAttrs, LONG sFormat, LONG sWidth, LONG sDepth, PHVPS phvps),
               (hvpsReserved, sAttrs, sFormat, sWidth, sDepth, phvps))

OS2_PASCAL_API(APIRET16, VioDestroyPS, (HVPS hvps), (ULONG hvps), (hvps))

OS2_PASCAL_API(APIRET16, VioAssociate, (LHANDLE hdc, HVPS hvps),
               (ULONG hvps, LHANDLE hdc), (hvps, hdc))

OS2_PASCAL_API(APIRET16, VioShowPS, (SHORT sDepth, SHORT sWidth, SHORT soffCell, HVPS hvps),
               (ULONG hvps, LONG soffCell, LONG sWidth, LONG sDepth), (hvps, soffCell, sWidth, sDepth))

OS2_PASCAL_API(APIRET16, VioGetOrg, (PSHORT psRow, PSHORT psColumn, HVPS hvps),
               (ULONG hvps, PSHORT psColumn, PSHORT psRow), (hvps, psColumn, psRow))

OS2_PASCAL_API(APIRET16, VioSetOrg, (SHORT sRow, SHORT sColumn, HVPS hvps),
               (ULONG hvps, LONG sColumn, LONG sRow), (hvps, sColumn, sRow))

OS2_PASCAL_API(APIRET16, VioGetDeviceCellSize, (PSHORT psHeight, PSHORT psWidth, HVPS hvps),
               (ULONG hvps, PSHORT psWidth, PSHORT psHeight), (hvps, psWidth, psHeight))

OS2_PASCAL_API(APIRET16, VioSetDeviceCellSize, (SHORT sHeight, SHORT sWidth, HVPS hvps),
               (ULONG hvps, LONG sWidth, LONG sHeight), (hvps, sWidth, sHeight))


/* ── KBD ────────────────────────────────────────────────────────────── */

#define IO_WAIT    0
#define IO_NOWAIT  1

#define KEYBOARD_ECHO_ON      0x0001
#define KEYBOARD_ECHO_OFF     0x0002
#define KEYBOARD_BINARY_MODE  0x0004
#define KEYBOARD_ASCII_MODE   0x0008
#define KEYBOARD_MODIFY_STATE      0x0010
#define KEYBOARD_MODIFY_INTERIM    0x0020
#define KEYBOARD_MODIFY_TURNAROUND 0x0040
#define KEYBOARD_2B_TURNAROUND     0x0080

typedef struct _KBDKEYINFO {
    UCHAR  chChar;
    UCHAR  chScan;
    UCHAR  fbStatus;
    UCHAR  bNlsShift;
    USHORT fsState;
    ULONG  time;
} KBDKEYINFO, *PKBDKEYINFO;

typedef struct _KBDINFO {
    USHORT cb;
    USHORT fsMask;
    USHORT chTurnAround;
    USHORT fsInterim;
    USHORT fsState;
} KBDINFO, *PKBDINFO;

typedef struct _KBDHWID {
    USHORT cb;
    USHORT idKbd;
    USHORT reserved1;
    USHORT reserved2;
} KBDHWID, *PKBDHWID;

typedef struct _STRINGINBUF {
    USHORT cb;
    USHORT cchIn;
} STRINGINBUF, *PSTRINGINBUF;

OS2_PASCAL_API(APIRET16, KbdCharIn, (PKBDKEYINFO pkbci, USHORT fWait, HKBD hkbd),
               (ULONG hkbd, ULONG fWait, PKBDKEYINFO pkbci), (hkbd, fWait, pkbci))

OS2_PASCAL_API(APIRET16, KbdStringIn, (PCH pch, PSTRINGINBUF pchIn, USHORT fsWait, HKBD hkbd),
               (ULONG hkbd, ULONG fsWait, PSTRINGINBUF pchIn, PCH pch), (hkbd, fsWait, pchIn, pch))

OS2_PASCAL_API(APIRET16, KbdGetStatus, (PKBDINFO pkbdinfo, HKBD hkbd),
               (ULONG hkbd, PKBDINFO pkbdinfo), (hkbd, pkbdinfo))

OS2_PASCAL_API(APIRET16, KbdSetStatus, (PKBDINFO pkbdinfo, HKBD hkbd),
               (ULONG hkbd, PKBDINFO pkbdinfo), (hkbd, pkbdinfo))

OS2_PASCAL_API(APIRET16, KbdPeek, (PKBDKEYINFO pkbci, HKBD hkbd),
               (ULONG hkbd, PKBDKEYINFO pkbci), (hkbd, pkbci))

OS2_PASCAL_API(APIRET16, KbdFlushBuffer, (HKBD hkbd),
               (ULONG hkbd), (hkbd))

OS2_PASCAL_API(APIRET16, KbdGetCp, (ULONG ulReserved, PUSHORT pidCP, HKBD hkbd),
               (ULONG hkbd, PUSHORT pidCP, ULONG ulReserved), (hkbd, pidCP, ulReserved))

OS2_PASCAL_API(APIRET16, KbdSetCp, (USHORT usReserved, USHORT pidCP, HKBD hkbd),
               (ULONG hkbd, ULONG pidCP, ULONG usReserved), (hkbd, pidCP, usReserved))

OS2_PASCAL_API(APIRET16, KbdGetHWID, (PKBDHWID pkbdhwid, HKBD hkbd),
               (ULONG hkbd, PKBDHWID pkbdhwid), (hkbd, pkbdhwid))

OS2_PASCAL_API(APIRET16, KbdSetHWID, (PKBDHWID pkbdhwid, HKBD hkbd),
               (ULONG hkbd, PKBDHWID pkbdhwid), (hkbd, pkbdhwid))

OS2_PASCAL_API(APIRET16, KbdSetCustXt, (PUSHORT pusTransTbl, HKBD hkbd),
               (ULONG hkbd, PUSHORT pusTransTbl), (hkbd, pusTransTbl))

OS2_PASCAL_API(APIRET16, KbdSetFgnd, (VOID),
               (VOID), ())

OS2_PASCAL_API(APIRET16, KbdOpen, (PHKBD phkbd),
               (PHKBD phkbd), (phkbd))

OS2_PASCAL_API(APIRET16, KbdClose, (HKBD hkbd),
               (ULONG hkbd), (hkbd))

OS2_PASCAL_API(APIRET16, KbdGetFocus, (USHORT fWait, HKBD hkbd),
               (ULONG hkbd, ULONG fWait), (hkbd, fWait))

OS2_PASCAL_API(APIRET16, KbdFreeFocus, (HKBD hkbd),
               (ULONG hkbd), (hkbd))

typedef struct _KBDTRANS {
    UCHAR  chChar;
    UCHAR  chScan;
    UCHAR  fbStatus;
    UCHAR  bNlsShift;
    USHORT fsState;
    ULONG  time;
    USHORT fsDD;
    USHORT fsXlate;
    USHORT fsShift;
    USHORT sZero;
} KBDTRANS, *PKBDTRANS;

#define KBDSTF_RIGHTSHIFT     0x0001
#define KBDSTF_LEFTSHIFT      0x0002
#define KBDSTF_CONTROL        0x0004
#define KBDSTF_ALT            0x0008
#define KBDSTF_CAPSLOCK_ON    0x0040
#define KBDTRF_FINAL_CHAR_IN  0x40

OS2_PASCAL_API(APIRET16, KbdXlate, (PKBDTRANS pkbdtrans, HKBD hkbd),
               (ULONG hkbd, PKBDTRANS pkbdtrans), (hkbd, pkbdtrans))

OS2_PASCAL_API(APIRET16, KbdSynch, (USHORT fWait),
               (ULONG fWait), (fWait))


/* ── MOU ────────────────────────────────────────────────────────────── */

#define MOU_NOWAIT  0
#define MOU_WAIT    1

#define MOUSE_MOTION                0x0001
#define MOUSE_MOTION_WITH_BN1_DOWN  0x0002
#define MOUSE_BN1_DOWN              0x0004
#define MOUSE_MOTION_WITH_BN2_DOWN  0x0008
#define MOUSE_BN2_DOWN              0x0010
#define MOUSE_MOTION_WITH_BN3_DOWN  0x0020
#define MOUSE_BN3_DOWN              0x0040

#define MOUSE_QUEUEBUSY         0x0001
#define MOUSE_BLOCKREAD         0x0002
#define MOUSE_FLUSH             0x0004
#define MOUSE_UNSUPPORTED_MODE  0x0008
#define MOUSE_DISABLED          0x0100
#define MOUSE_MICKEYS           0x0200

typedef struct _MOUEVENTINFO {
    USHORT fs;
    ULONG  time;
    SHORT  row;
    SHORT  col;
} MOUEVENTINFO, *PMOUEVENTINFO;

typedef struct _PTRLOC {
    USHORT row;
    USHORT col;
} PTRLOC, *PPTRLOC;

typedef struct _SCALEFACT {
    USHORT rowScale;
    USHORT colScale;
} SCALEFACT, *PSCALEFACT;

typedef struct _MOUQUEINFO {
    USHORT cEvents;
    USHORT cmaxEvents;
} MOUQUEINFO, *PMOUQUEINFO;

typedef struct _NOPTRRECT {
    USHORT row;
    USHORT col;
    USHORT cRow;
    USHORT cCol;
} NOPTRRECT, *PNOPTRRECT;

/* MouGetThreshold / MouSetThreshold: usLength = sizeof(THRESHOLD). */
typedef struct _THRESHOLD {
    USHORT usLength;
    USHORT usLevel1;
    USHORT usLev1Mult;
    USHORT usLevel2;
    USHORT usLev2Mult;
} THRESHOLD, *PTHRESHOLD;

typedef struct _PTRSHAPE {
    USHORT cb;
    USHORT col;
    USHORT row;
    USHORT colHot;
    USHORT rowHot;
} PTRSHAPE, *PPTRSHAPE;

OS2_PASCAL_API(APIRET16, MouOpen, (PCSZ pszDvrName, PHMOU phmou),
               (PHMOU phmou, PCSZ pszDvrName), (phmou, pszDvrName))

OS2_PASCAL_API(APIRET16, MouClose, (HMOU hmou),
               (ULONG hmou), (hmou))

OS2_PASCAL_API(APIRET16, MouReadEventQue, (PMOUEVENTINFO pmouevEvent, PUSHORT pfWait, HMOU hmou),
               (ULONG hmou, PUSHORT pfWait, PMOUEVENTINFO pmouevEvent), (hmou, pfWait, pmouevEvent))

OS2_PASCAL_API(APIRET16, MouFlushQue, (HMOU hmou),
               (ULONG hmou), (hmou))

OS2_PASCAL_API(APIRET16, MouDrawPtr, (HMOU hmou),
               (ULONG hmou), (hmou))

OS2_PASCAL_API(APIRET16, MouSynch, (USHORT fWait),
               (ULONG fWait), (fWait))

OS2_PASCAL_API(APIRET16, MouGetHotKey, (PUSHORT pfsButtons, HMOU hmou),
               (ULONG hmou, PUSHORT pfsButtons), (hmou, pfsButtons))

OS2_PASCAL_API(APIRET16, MouSetHotKey, (PUSHORT pfsButtons, HMOU hmou),
               (ULONG hmou, PUSHORT pfsButtons), (hmou, pfsButtons))

OS2_PASCAL_API(APIRET16, MouGetThreshold, (PTHRESHOLD pthreshold, HMOU hmou),
               (ULONG hmou, PTHRESHOLD pthreshold), (hmou, pthreshold))

OS2_PASCAL_API(APIRET16, MouSetThreshold, (PTHRESHOLD pthreshold, HMOU hmou),
               (ULONG hmou, PTHRESHOLD pthreshold), (hmou, pthreshold))

OS2_PASCAL_API(APIRET16, MouRegister, (PCSZ pszModName, PCSZ pszEntryName, ULONG flFuncs),
               (ULONG flFuncs, PCSZ pszEntryName, PCSZ pszModName), (flFuncs, pszEntryName, pszModName))

OS2_PASCAL_API(APIRET16, MouDeRegister, (VOID), (VOID), ())

OS2_PASCAL_API(APIRET16, MouInitReal, (PCSZ pszDvrName),
               (PCSZ pszDvrName), (pszDvrName))

OS2_PASCAL_API(APIRET16, MouRemovePtr, (PNOPTRRECT pmourtRect, HMOU hmou),
               (ULONG hmou, PNOPTRRECT pmourtRect), (hmou, pmourtRect))

OS2_PASCAL_API(APIRET16, MouGetNumButtons, (PUSHORT pcButtons, HMOU hmou),
               (ULONG hmou, PUSHORT pcButtons), (hmou, pcButtons))

OS2_PASCAL_API(APIRET16, MouGetNumMickeys, (PUSHORT pcMickeys, HMOU hmou),
               (ULONG hmou, PUSHORT pcMickeys), (hmou, pcMickeys))

OS2_PASCAL_API(APIRET16, MouGetNumQueEl, (PMOUQUEINFO qmouqi, HMOU hmou),
               (ULONG hmou, PMOUQUEINFO qmouqi), (hmou, qmouqi))

OS2_PASCAL_API(APIRET16, MouGetEventMask, (PUSHORT pfsEvents, HMOU hmou),
               (ULONG hmou, PUSHORT pfsEvents), (hmou, pfsEvents))

OS2_PASCAL_API(APIRET16, MouSetEventMask, (PUSHORT pfsEvents, HMOU hmou),
               (ULONG hmou, PUSHORT pfsEvents), (hmou, pfsEvents))

OS2_PASCAL_API(APIRET16, MouGetDevStatus, (PUSHORT pfsDevStatus, HMOU hmou),
               (ULONG hmou, PUSHORT pfsDevStatus), (hmou, pfsDevStatus))

OS2_PASCAL_API(APIRET16, MouSetDevStatus, (PUSHORT pfsDevStatus, HMOU hmou),
               (ULONG hmou, PUSHORT pfsDevStatus), (hmou, pfsDevStatus))

OS2_PASCAL_API(APIRET16, MouGetPtrPos, (PPTRLOC pmouLoc, HMOU hmou),
               (ULONG hmou, PPTRLOC pmouLoc), (hmou, pmouLoc))

OS2_PASCAL_API(APIRET16, MouSetPtrPos, (PPTRLOC pmouLoc, HMOU hmou),
               (ULONG hmou, PPTRLOC pmouLoc), (hmou, pmouLoc))

OS2_PASCAL_API(APIRET16, MouGetScaleFact, (PSCALEFACT pmouscFactors, HMOU hmou),
               (ULONG hmou, PSCALEFACT pmouscFactors), (hmou, pmouscFactors))

OS2_PASCAL_API(APIRET16, MouSetScaleFact, (PSCALEFACT pmouscFactors, HMOU hmou),
               (ULONG hmou, PSCALEFACT pmouscFactors), (hmou, pmouscFactors))

OS2_PASCAL_API(APIRET16, MouGetPtrShape, (PBYTE pBuf, PPTRSHAPE pmoupsInfo, HMOU hmou),
               (ULONG hmou, PPTRSHAPE pmoupsInfo, PBYTE pBuf), (hmou, pmoupsInfo, pBuf))

OS2_PASCAL_API(APIRET16, MouSetPtrShape, (PBYTE pBuf, PPTRSHAPE pmoupsInfo, HMOU hmou),
               (ULONG hmou, PPTRSHAPE pmoupsInfo, PBYTE pBuf), (hmou, pmoupsInfo, pBuf))


#pragma pack(pop)

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_OS2_SUB_H */
