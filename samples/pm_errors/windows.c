/* SPDX-License-Identifier: GPL-3.0-or-later */
/* windows.c - the errors of the calls on windows. */
#include "pm_errors.h"

#define NO_FCF   0x00100000UL /* a bit that is no frame creation flag */
#define NO_STYLE 0x00200000UL /* nor a window style */

static HWND make(HWND parent, HWND owner, ULONG style, LONG cx, ULONG id)
{
    return WinCreateWindow(parent, WC_STATIC, (PCSZ)"text", style, 0, 0, cx, 10, owner, HWND_TOP, id, NULL, NULL);
}

static HWND make_standard(HWND parent, ULONG style, PULONG flags, PCSZ class)
{
    HWND inside;
    return WinCreateStdWindow(parent, style, flags, class, (PCSZ)"title", 0, NULLHANDLE, 1, &inside);
}

static void made_and_ended(void)
{
    ULONG none = 0, unknown = NO_FCF;
    CLASSINFO info;
    FRAMECDATA data = { sizeof(FRAMECDATA), NO_FCF, 0, 0 };
    FRAMECDATA fine = { sizeof(FRAMECDATA), FCF_TITLEBAR, 0, 0 };

    P(WinCreateWindow, PMERR_INVALID_HWND, "no such parent", make(BAD_HWND, client, 0, 10, 5) == NULLHANDLE);
    P(WinCreateWindow, PMERR_INVALID_HWND, "no such owner", make(client, BAD_HWND, 0, 10, 5) == NULLHANDLE);
    P(WinCreateWindow, PMERR_INVALID_FLAG, "a style PM does not define", make(client, client, NO_STYLE, 10, 5) == NULLHANDLE);
    P(WinCreateWindow, PMERR_INVALID_PARAMETERS, "a width past 16 bits", make(client, client, 0, 40000, 5) == NULLHANDLE);
    P(WinCreateWindow, PMERR_INVALID_PARAMETERS, "an id past 16 bits", make(client, client, 0, 10, 0x10000) == NULLHANDLE);

    P(WinCreateWindow, PMERR_INVALID_PARM, "nobody's class", WinCreateWindow(client, (PCSZ)"Nobody's", (PCSZ)"", 0, 0, 0, 10, 10, client, HWND_TOP, 5, NULL, NULL) == NULLHANDLE);
    P(WinCreateStdWindow, PMERR_INVALID_HWND, "no such parent", make_standard(BAD_HWND, 0, &none, (PCSZ)"PmErrors") == NULLHANDLE);
    P(WinCreateStdWindow, PMERR_INVALID_FLAG, "a style PM does not define", make_standard(HWND_DESKTOP, NO_STYLE, &none, (PCSZ)"PmErrors") == NULLHANDLE);
    P(WinCreateStdWindow, PMERR_INVALID_FLAG, "a frame flag PM does not define", make_standard(HWND_DESKTOP, 0, &unknown, (PCSZ)"PmErrors") == NULLHANDLE);
    P(WinCreateStdWindow, PMERR_INVALID_INTEGER_ATOM, "an atom that is no class", make_standard(HWND_DESKTOP, 0, &none, (PCSZ)0xFFFF0077UL) == NULLHANDLE);
    P(WinCreateStdWindow, PMERR_INVALID_ATOM_NAME, "a long name", make_standard(HWND_DESKTOP, 0, &none, (PCSZ)long_name) == NULLHANDLE);
    P(WinCreateStdWindow, PMERR_ATOM_NAME_NOT_FOUND, "nobody's class", make_standard(HWND_DESKTOP, 0, &none, (PCSZ)"Nobody's") == NULLHANDLE);
    P(WinCreateStdWindow, PMERR_INVALID_PARAMETERS, "no memory at the flags", make_standard(HWND_DESKTOP, 0, NOWHERE, (PCSZ)"PmErrors") == NULLHANDLE);

    P(WinRegisterClass, PMERR_INVALID_FLAG, "a style PM does not define", !WinRegisterClass(hab, (PCSZ)"Other", WinDefWindowProc, 0x00000100UL, 0));
    P(WinRegisterClass, PMERR_INVALID_FLAG, "a public class", !WinRegisterClass(hab, (PCSZ)"Other", WinDefWindowProc, CS_PUBLIC, 0));
    P(WinRegisterClass, PMERR_PARAMETER_OUT_OF_RANGE, "more than 65536 bytes of window words",
      !WinRegisterClass(hab, (PCSZ)"Other", WinDefWindowProc, 0, 65537));
    P(WinRegisterClass, PMERR_INVALID_ATOM_NAME, "a long name", !WinRegisterClass(hab, (PCSZ)long_name, WinDefWindowProc, 0, 0));
    P(WinRegisterClass, PMERR_INVALID_ATOM_NAME, "no name", !WinRegisterClass(hab, NULL, WinDefWindowProc, 0, 0));
    P(WinQueryClassInfo, PMERR_INVALID_INTEGER_ATOM, "an atom that is no class", !WinQueryClassInfo(hab, (PCSZ)0xFFFF0077UL, &info));
    P(WinQueryClassInfo, PMERR_INVALID_ATOM_NAME, "a long name", !WinQueryClassInfo(hab, (PCSZ)long_name, &info));
    P(WinQueryClassInfo, PMERR_ATOM_NAME_NOT_FOUND, "nobody's class", !WinQueryClassInfo(hab, (PCSZ)"Nobody's", &info));

    P(WinCreateFrameControls, PMERR_INVALID_HWND, "no such window", !WinCreateFrameControls(BAD_HWND, &fine, NULL));
    P(WinCreateFrameControls, PMERR_INVALID_FLAG, "a flag PM does not define", !WinCreateFrameControls(frame, &data, NULL));
    P(WinDestroyWindow, PMERR_INVALID_HWND, "no such window", !WinDestroyWindow(BAD_HWND));
}

static void asked(void)
{
    CHAR text[20];
    CLASSINFO info;
    SWP swp;
    RECTL rcl = { 0, 0, 10, 10 };
    POINTL pt = { 1, 1 };
    HWND inside;
    PID pid;
    TID tid;

    (void)info;
    P(WinQueryClassName, PMERR_INVALID_HWND, "no such window", WinQueryClassName(BAD_HWND, sizeof text, text) == 0);
    P(WinQueryClassName, PMERR_INVALID_STRING_PARM, "no memory for it", WinQueryClassName(client, 20, nothing) == 0);
    P(WinQueryDesktopWindow, PMERR_INV_HDC, "no such device context", WinQueryDesktopWindow(hab, (HDC)BAD) == NULLHANDLE);
    P(WinQueryWindow, PMERR_INVALID_HWND, "no such window", WinQueryWindow(BAD_HWND, QW_PARENT) == NULLHANDLE);
    P(WinQueryWindow, PMERR_PARAMETER_OUT_OF_RANGE, "no such relation", WinQueryWindow(client, 99) == NULLHANDLE);
    P(WinQueryWindowPos, PMERR_INVALID_HWND, "no such window", !WinQueryWindowPos(BAD_HWND, &swp));
    P(WinQueryWindowRect, PMERR_INVALID_HWND, "no such window", !WinQueryWindowRect(BAD_HWND, &rcl));
    P(WinQueryWindowRect, PMERR_INVALID_PARAMETERS, "no memory for it", !WinQueryWindowRect(client, nothing));
    P(WinQueryWindowText, PMERR_INVALID_HWND, "no such window", WinQueryWindowText(BAD_HWND, sizeof text, text) == 0);
    P(WinQueryWindowText, PMERR_INVALID_PARAMETERS, "no memory for it", WinQueryWindowText(frame, 20, nothing) == 0);
    P(WinQueryWindowTextLength, PMERR_INVALID_HWND, "no such window", WinQueryWindowTextLength(BAD_HWND) == 0);
    P(WinQueryWindowDC, PMERR_INVALID_HWND, "no such window", WinQueryWindowDC(BAD_HWND) == NULLHANDLE);
    P(WinQueryWindowProcess, PMERR_INVALID_HWND, "no such window", !WinQueryWindowProcess(BAD_HWND, &pid, &tid));
    P(WinQueryAnchorBlock, PMERR_INVALID_HWND, "no such window", WinQueryAnchorBlock(BAD_HWND) == NULLHANDLE);
    P(WinQueryUpdateRect, PMERR_INVALID_HWND, "no such window", !WinQueryUpdateRect(BAD_HWND, &rcl));
    P(WinIsChild, PMERR_INVALID_HWND, "no such window", !WinIsChild(BAD_HWND, client));
    P(WinIsWindow, PMERR_INVALID_HWND, "no such window", !WinIsWindow(hab, BAD_HWND));
    P(WinIsWindowEnabled, PMERR_INVALID_HWND, "no such window", !WinIsWindowEnabled(BAD_HWND));
    P(WinIsWindowShowing, PMERR_INVALID_HWND, "no such window", !WinIsWindowShowing(BAD_HWND));
    P(WinIsWindowVisible, PMERR_INVALID_HWND, "no such window", !WinIsWindowVisible(BAD_HWND));
    P(WinBeginEnumWindows, PMERR_INVALID_HWND, "no such window", WinBeginEnumWindows(BAD_HWND) == NULLHANDLE);
    P(WinGetNextWindow, PMERR_INVALID_HENUM, "no such enumeration", WinGetNextWindow((HENUM)BAD) == NULLHANDLE);
    P(WinEndEnumWindows, PMERR_INVALID_HENUM, "no such enumeration", !WinEndEnumWindows((HENUM)BAD));
    P(WinWindowFromID, PMERR_INVALID_HWND, "no such window", WinWindowFromID(BAD_HWND, FID_CLIENT) == NULLHANDLE);
    P(WinMultWindowFromIDs, PMERR_INVALID_HWND, "no such window", WinMultWindowFromIDs(BAD_HWND, &inside, FID_CLIENT, FID_CLIENT) <= 0);
    P(WinWindowFromPoint, PMERR_INVALID_HWND, "no such window", WinWindowFromPoint(BAD_HWND, &pt, FALSE) == NULLHANDLE);
    P(WinMapWindowPoints, PMERR_INVALID_HWND, "no such window", !WinMapWindowPoints(BAD_HWND, client, &pt, 1));
    P(WinCalcFrameRect, PMERR_INVALID_HWND, "no such window", !WinCalcFrameRect(BAD_HWND, &rcl, TRUE));
    P(WinGetMaxPosition, PMERR_INVALID_HWND, "no such window", !WinGetMaxPosition(BAD_HWND, &swp));
    P(WinGetMinPosition, PMERR_INVALID_HWND, "no such window", !WinGetMinPosition(BAD_HWND, &swp, NULL));
}

/* The words of a window: PmErrors has 8 bytes of them. */
static void words(void)
{
    enum { PAST = 1000 };
    P(WinQueryWindowPtr, PMERR_INVALID_HWND, "no such window", WinQueryWindowPtr(BAD_HWND, 0) == NULL);
    P(WinQueryWindowPtr, PMERR_PARAMETER_OUT_OF_RANGE, "past the words", WinQueryWindowPtr(client, PAST) == NULL);
    P(WinQueryWindowULong, PMERR_INVALID_HWND, "no such window", WinQueryWindowULong(BAD_HWND, 0) == 0);
    P(WinQueryWindowULong, PMERR_PARAMETER_OUT_OF_RANGE, "past the words", WinQueryWindowULong(client, PAST) == 0);
    P(WinQueryWindowUShort, PMERR_INVALID_HWND, "no such window", WinQueryWindowUShort(BAD_HWND, 0) == 0);
    P(WinQueryWindowUShort, PMERR_PARAMETER_OUT_OF_RANGE, "past the words", WinQueryWindowUShort(client, PAST) == 0);
    P(WinSetWindowPtr, PMERR_INVALID_HWND, "no such window", !WinSetWindowPtr(BAD_HWND, 0, NULL));
    P(WinSetWindowPtr, PMERR_PARAMETER_OUT_OF_RANGE, "past the words", !WinSetWindowPtr(client, PAST, NULL));
    P(WinSetWindowULong, PMERR_INVALID_HWND, "no such window", !WinSetWindowULong(BAD_HWND, 0, 1));
    P(WinSetWindowULong, PMERR_PARAMETER_OUT_OF_RANGE, "past the words", !WinSetWindowULong(client, PAST, 1));
    P(WinSetWindowUShort, PMERR_INVALID_HWND, "no such window", !WinSetWindowUShort(BAD_HWND, 0, 1));
    P(WinSetWindowUShort, PMERR_PARAMETER_OUT_OF_RANGE, "past the words", !WinSetWindowUShort(client, PAST, 1));
    P(WinSetWindowBits, PMERR_INVALID_HWND, "no such window", !WinSetWindowBits(BAD_HWND, 0, 1, 1));
    P(WinSetWindowBits, PMERR_PARAMETER_OUT_OF_RANGE, "past the words", !WinSetWindowBits(client, PAST, 1, 1));
}

static void changed(void)
{
    SWP swp = { 0 };
    TRACKINFO track = { 0 };

    P(WinSetWindowPos, PMERR_INVALID_HWND, "no such window", !WinSetWindowPos(BAD_HWND, HWND_TOP, 0, 0, 1, 1, SWP_SIZE));
    P(WinSetWindowPos, PMERR_INVALID_FLAG, "a flag PM does not define", !WinSetWindowPos(client, HWND_TOP, 0, 0, 1, 1, 0x40000000UL));
    P(WinSetWindowPos, PMERR_INVALID_FLAG, "minimized and maximized", !WinSetWindowPos(frame, HWND_TOP, 0, 0, 1, 1, SWP_MINIMIZE | SWP_MAXIMIZE));
    swp.fl = SWP_SIZE;
    swp.hwnd = BAD_HWND;
    P(WinSetMultWindowPos, PMERR_INVALID_HWND, "no such window", !WinSetMultWindowPos(hab, &swp, 1));
    swp.fl = 0x40000000UL;
    swp.hwnd = client;
    P(WinSetMultWindowPos, PMERR_INVALID_FLAG, "a flag PM does not define", !WinSetMultWindowPos(hab, &swp, 1));
    P(WinSetParent, PMERR_INVALID_HWND, "no such window", !WinSetParent(BAD_HWND, client, FALSE));
    P(WinSetParent, PMERR_INVALID_HWND, "a parent below the window", !WinSetParent(frame, client, FALSE));
    P(WinSetOwner, PMERR_INVALID_HWND, "no such window", !WinSetOwner(BAD_HWND, client));
    P(WinSetWindowText, PMERR_INVALID_HWND, "no such window", !WinSetWindowText(BAD_HWND, (PCSZ)"text"));
    P(WinShowWindow, PMERR_INVALID_HWND, "no such window", !WinShowWindow(BAD_HWND, TRUE));
    P(WinEnableWindow, PMERR_INVALID_HWND, "no such window", !WinEnableWindow(BAD_HWND, TRUE));
    P(WinEnableWindowUpdate, PMERR_INVALID_HWND, "no such window", !WinEnableWindowUpdate(BAD_HWND, TRUE));
    P(WinUpdateWindow, PMERR_INVALID_HWND, "no such window", !WinUpdateWindow(BAD_HWND));
    P(WinFlashWindow, PMERR_INVALID_HWND, "no such window", !WinFlashWindow(BAD_HWND, FALSE));
    P(WinSubclassWindow, PMERR_INVALID_HWND, "no such window", WinSubclassWindow(BAD_HWND, WinDefWindowProc) == NULL);
    P(WinLockWindowUpdate, PMERR_INVALID_HWND, "no such window", !WinLockWindowUpdate(HWND_DESKTOP, BAD_HWND));
    P(WinTrackRect, PMERR_INVALID_HWND, "no such window", !WinTrackRect(BAD_HWND, NULLHANDLE, &track));
    P(WinShowTrackRect, PMERR_INVALID_HWND, "no such window", !WinShowTrackRect(BAD_HWND, TRUE));
    P(WinShowTrackRect, PMERR_INVALID_HWND, "nothing is tracked", !WinShowTrackRect(client, TRUE));
    P(WinQueryActiveWindow, PMERR_INVALID_HWND, "no such desktop", WinQueryActiveWindow(BAD_HWND) == NULLHANDLE);
    P(WinSetActiveWindow, PMERR_INVALID_HWND, "no such window", !WinSetActiveWindow(HWND_DESKTOP, BAD_HWND));
    P(WinSetActiveWindow, PMERR_INVALID_HWND, "no such desktop", !WinSetActiveWindow(BAD_HWND, frame));
    P(WinQueryFocus, PMERR_INVALID_HWND, "no such desktop", WinQueryFocus(BAD_HWND) == NULLHANDLE);
    P(WinSetFocus, PMERR_INVALID_HWND, "no such window", !WinSetFocus(HWND_DESKTOP, BAD_HWND));
    P(WinSetFocus, PMERR_INVALID_HWND, "no such desktop", !WinSetFocus(BAD_HWND, client));
    P(WinFocusChange, PMERR_INVALID_HWND, "no such window", !WinFocusChange(HWND_DESKTOP, BAD_HWND, 0));
    P(WinFocusChange, PMERR_INVALID_FLAG, "a flag of its own", !WinFocusChange(HWND_DESKTOP, client, 0x40));
    P(WinQueryCapture, PMERR_INVALID_HWND, "no such desktop", WinQueryCapture(BAD_HWND) == NULLHANDLE);
    P(WinSetCapture, PMERR_INVALID_HWND, "no such window", !WinSetCapture(HWND_DESKTOP, BAD_HWND));
    P(WinSetCapture, PMERR_INVALID_HWND, "no such desktop", !WinSetCapture(BAD_HWND, client));
}

static VOID APIENTRY another_thread(ULONG_PTR arg)
{
    HMQ own = WinCreateMsgQueue(hab, 0);
    (void)arg;
    P(WinSetFocus, PMERR_CANNOT_SET_FOCUS, "another thread is changing it", !WinSetFocus(HWND_DESKTOP, client));
    P(WinFocusChange, PMERR_CANNOT_SET_FOCUS, "another thread is changing it", !WinFocusChange(HWND_DESKTOP, client, 0));
    WinDestroyMsgQueue(own);
}

/* A window told of the focus: a second thread tries to change it now. */
static MRESULT EXPENTRY told_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    TID tid;
    if (msg == WM_SETFOCUS && SHORT1FROMMP(mp2)) {
        needs("a thread", DosCreateThread(&tid, another_thread, 0, 0, 65536) == NO_ERROR);
        DosWaitThread(&tid, DCWW_WAIT);
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

static void focus_taken(void)
{
    HWND told;
    needs("a class", WinRegisterClass(hab, (PCSZ)"Told", told_proc, 0, 0));
    told = WinCreateWindow(client, (PCSZ)"Told", (PCSZ)"", WS_VISIBLE, 0, 0, 10, 10, client, HWND_TOP, 9, NULL, NULL);
    needs("the focus", WinSetFocus(HWND_DESKTOP, told));
    WinSetFocus(HWND_DESKTOP, client);
    WinDestroyWindow(told);
}

void windows(void)
{
    focus_taken();
    made_and_ended();
    asked();
    words();
    changed();
}

void windows_without_queue(void)
{
    TRACKINFO track = { 0 };
    P(WinCreateWindow, PMERR_NO_MSG_QUEUE, "a thread without a queue", make(HWND_DESKTOP, NULLHANDLE, 0, 10, 5) == NULLHANDLE);
    P(WinTrackRect, PMERR_NO_MSG_QUEUE, "a thread without a queue", !WinTrackRect(client, NULLHANDLE, &track));
}
