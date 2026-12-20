// SPDX-License-Identifier: GPL-3.0-or-later
// samples/cxx_callback_test - C++ exceptions through Warpine's calls into
// the program (ADR-0207): thrown in a window procedure or a hook, caught by
// the code that called the API (WinSendMsg, WinDispatchMsg,
// WinCallMsgFilter), destructors of the frames between run, and Warpine's
// calls go on as before. An exception thrown in WM_DESTROY is caught
// around WinDestroyWindow, the windows gone (ADR-0207 addendum
// 2026-12-18, the third). The calls whose API has something to finish are
// left too, Warpine finishing it (round thirty-one): a modal loop
// (WinMessageBox, WinProcessDlg), a dialog's creation (WM_INITDLG), owner
// drawing (BN_PAINT), and the hooks of WinSetMsgInterest, WinSendMsg,
// WinGetMsg and WinDrawText. With the argument "refused", an exception
// thrown in a drag's DM_DRAGOVER (a drag ends with messages to its windows,
// calls that cannot be made while the program unwinds) ends the program
// through std::terminate; the session's script moves the pointer over the
// window. An exception thrown in a DLL's
// initialization (cbinit.cc) is caught around DosLoadModule, which gives
// no handle (ADR-0207 addendum 2026-12-18); one thrown in a DLL's
// termination (cbterm.cc) around DosFreeModule, the module gone (second
// addendum of 2026-12-18).
#include <os2.h>
#include <cstdio>
#include <cstring>
#include <cstdlib>
#include <exception>

static int passed, total;

static void check(const char *what, bool ok)
{
    total++;
    if (ok) passed++;
    std::printf("cxx_callback_test: %s %s\n", ok ? "ok  " : "FAIL", what);
}

struct Thrown { int code; };

// Counts its destructor's runs: frames left by an exception run them.
static int guards_ended;
struct Guard { ~Guard() { guards_ended++; } };

static const ULONG UM_THROW = WM_USER + 1;   // throws Thrown{mp1}
static const ULONG UM_NESTED = WM_USER + 2;  // sends UM_THROW, catches it, returns 42
static const ULONG UM_PLAIN = WM_USER + 3;   // returns 7
static const ULONG ID_BUTTON = 7;
static bool throw_destroy, throw_paint, throw_init;
static int paints, dlg_destroys, plains;
static HWND made_dlg;

static MRESULT EXPENTRY client_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    switch (msg) {
    case UM_THROW: {
        Guard g;
        throw Thrown{(int)(LONG)LONGFROMMP(mp1)};
    }
    case UM_NESTED:
        try {
            WinSendMsg(hwnd, UM_THROW, MPFROMLONG(5), 0);
        } catch (const Thrown &t) {
            return MRFROMLONG(t.code == 5 ? 42 : 0);
        }
        return MRFROMLONG(0);
    case UM_PLAIN:
        plains++;
        return MRFROMLONG(7);
    case WM_CONTROL:
        // A user button asks its owner to paint it.
        if (SHORT1FROMMP(mp1) == ID_BUTTON && SHORT2FROMMP(mp1) == BN_PAINT) {
            paints++;
            if (throw_paint) {
                Guard g;
                throw Thrown{16};
            }
            return 0;
        }
        break;
    case DM_DRAGOVER:
        std::printf("cxx_callback_test: throwing from DM_DRAGOVER\n");
        std::fflush(stdout);
        throw Thrown{10};
    case WM_DESTROY:
        if (throw_destroy) {
            Guard g;
            throw Thrown{9};
        }
        break;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

static BOOL EXPENTRY filter_hook(HAB, PQMSG, ULONG msgf)
{
    Guard g;
    throw Thrown{(int)msgf};
}

// A message-control hook: its API, WinSetMsgInterest, has its interest
// still to set; left by an exception, the interest stays as it was.
static BOOL EXPENTRY control_hook(HAB, LONG, HWND, PCSZ, ULONG, LONG, PBOOL)
{
    Guard g;
    throw Thrown{10};
}

// A send hook: WinSendMsg makes its call after it.
static VOID EXPENTRY send_hook(HAB, PSMHSTRUCT, BOOL)
{
    Guard g;
    throw Thrown{14};
}

// An input hook: WinGetMsg gives the message back after it.
static BOOL EXPENTRY input_hook(HAB, PQMSG, ULONG)
{
    Guard g;
    throw Thrown{15};
}

// A find-word hook: WinDrawText breaks its line after it.
static BOOL EXPENTRY word_hook(USHORT, PSZ, ULONG, ULONG, PULONG, PULONG, PULONG)
{
    Guard g;
    throw Thrown{18};
}

static MRESULT EXPENTRY dlg_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    switch (msg) {
    case WM_INITDLG:
        made_dlg = hwnd;
        if (throw_init) {
            Guard g;
            throw Thrown{13};
        }
        break;
    case UM_THROW: {
        Guard g;
        throw Thrown{(int)(LONG)LONGFROMMP(mp1)};
    }
    case WM_DESTROY:
        dlg_destroys++;
        break;
    }
    return WinDefDlgProc(hwnd, msg, mp1, mp2);
}

// The dialog of the program's resources (cxx_callback_test.rc).
static const ULONG ID_DLG = 100;
static HWND make_dialog(HWND owner) { return WinLoadDlg(HWND_DESKTOP, owner, dlg_proc, NULLHANDLE, ID_DLG, NULL); }

// Read and dispatch what waits, up to `tries` times 20 ms, until `*seen`.
static void drain(HAB hab, const int *seen, int tries)
{
    QMSG q;
    for (int i = 0; i < tries && *seen == 0; i++) {
        while (WinPeekMsg(hab, &q, NULLHANDLE, 0, 0, PM_REMOVE)) WinDispatchMsg(hab, &q);
        if (*seen == 0) DosSleep(20);
    }
}

template <typename F> static PFN as_pfn(F *f) { return reinterpret_cast<PFN>(reinterpret_cast<void (*)()>(f)); }

// The calls whose API has something to finish after the program returns
// (round thirty-one): left by an exception, Warpine finishes it.
static void work_left_checks(HAB hab, HMQ hmq, HWND frame, HWND client)
{
    QMSG qmsg;
    int caught = 0;

    // A modal loop: the message box dispatches the thread's messages.
    WinPostMsg(client, UM_THROW, MPFROMLONG(11), 0);
    try {
        WinMessageBox(HWND_DESKTOP, frame, "text", "title", 0, MB_OK);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    check("thrown in a message box's loop, caught around WinMessageBox", caught == 11);
    check("-> its owner takes input again", WinIsWindowEnabled(frame));

    // A dialog's own loop: the dialog stays, dismissed (WinProcessDlg
    // destroys none).
    HWND dlg = make_dialog(frame);
    caught = 0;
    guards_ended = 0;
    WinPostMsg(dlg, UM_THROW, MPFROMLONG(12), 0);
    try {
        WinProcessDlg(dlg);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    check("thrown in a dialog procedure, caught around WinProcessDlg", dlg != NULLHANDLE && caught == 12 && guards_ended == 1);
    check("-> the owner enabled, the dialog still there", WinIsWindowEnabled(frame) && WinIsWindow(hab, dlg));
    check("-> and destroyed as any window", WinDestroyWindow(dlg) && dlg_destroys == 1);

    // A dialog being made: it goes without more calls.
    caught = 0;
    dlg_destroys = 0;
    throw_init = true;
    try {
        make_dialog(frame);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    throw_init = false;
    check("thrown in WM_INITDLG, caught around WinLoadDlg", caught == 13);
    check("-> the dialog gone without WM_DESTROY", made_dlg != NULLHANDLE && !WinIsWindow(hab, made_dlg) && dlg_destroys == 0);
    dlg = make_dialog(frame);
    check("-> the next dialog is made", dlg != NULLHANDLE && WinDestroyWindow(dlg));

    // WinDlgBox: its dialog is destroyed with the loop, no call made.
    caught = 0;
    dlg_destroys = 0;
    WinPostMsg(client, UM_THROW, MPFROMLONG(19), 0);
    try {
        WinDlgBox(HWND_DESKTOP, frame, dlg_proc, NULLHANDLE, ID_DLG, NULL);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    check("thrown in WinDlgBox's loop, caught around it", caught == 19);
    check("-> the owner enabled, the dialog gone without WM_DESTROY",
          WinIsWindowEnabled(frame) && made_dlg != NULLHANDLE && !WinIsWindow(hab, made_dlg) && dlg_destroys == 0);

    // The message-control hook: the interest is not changed.
    caught = 0;
    WinSetHook(hab, hmq, HK_MSGCONTROL, as_pfn(control_hook), NULLHANDLE);
    try {
        WinSetMsgInterest(client, UM_PLAIN, SMI_NOINTEREST);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    WinReleaseHook(hab, hmq, HK_MSGCONTROL, as_pfn(control_hook), NULLHANDLE);
    check("thrown in a message-control hook, caught around WinSetMsgInterest", caught == 10);
    WinPostMsg(client, UM_PLAIN, 0, 0);
    check("-> the interest as it was: the message is still read", WinPeekMsg(hab, &qmsg, client, UM_PLAIN, UM_PLAIN, PM_REMOVE));

    // The send hook: the send is not made; the next one is, with its hooks.
    caught = 0;
    plains = 0;
    WinSetHook(hab, hmq, HK_SENDMSG, as_pfn(send_hook), NULLHANDLE);
    try {
        WinSendMsg(client, UM_PLAIN, 0, 0);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    int again = 0;
    try {
        WinSendMsg(client, UM_PLAIN, 0, 0);
    } catch (const Thrown &t) {
        again = t.code;
    }
    WinReleaseHook(hab, hmq, HK_SENDMSG, as_pfn(send_hook), NULLHANDLE);
    check("thrown in a send hook, caught around WinSendMsg, twice", caught == 14 && again == 14);
    check("-> the sends not made", plains == 0);
    check("-> a send without the hook returns its result", LONGFROMMR(WinSendMsg(client, UM_PLAIN, 0, 0)) == 7);

    // The input hook: the message it saw is dropped; the next is read.
    caught = 0;
    WinPostMsg(client, UM_PLAIN, MPFROMLONG(1), 0);
    WinSetHook(hab, hmq, HK_INPUT, as_pfn(input_hook), NULLHANDLE);
    try {
        WinGetMsg(hab, &qmsg, client, UM_PLAIN, UM_PLAIN);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    WinReleaseHook(hab, hmq, HK_INPUT, as_pfn(input_hook), NULLHANDLE);
    check("thrown in an input hook, caught around WinGetMsg", caught == 15);
    WinPostMsg(client, UM_PLAIN, MPFROMLONG(2), 0);
    check("-> the next message is read", WinGetMsg(hab, &qmsg, client, UM_PLAIN, UM_PLAIN) && LONGFROMMP(qmsg.mp1) == 2);

    // The find-word hook: the text is not drawn; the next call draws it.
    {
        static CHAR text[] = "aaaa bbbb cccc";
        HPS hps = WinGetPS(client);
        RECTL rc = { 0, 0, 0, 40 };
        caught = 0;
        WinSetHook(hab, hmq, HK_FINDWORD, as_pfn(word_hook), NULLHANDLE);
        try {
            WinDrawText(hps, 14, text, &rc, 0, 0, DT_WORDBREAK);
        } catch (const Thrown &t) {
            caught = t.code;
        }
        WinReleaseHook(hab, hmq, HK_FINDWORD, as_pfn(word_hook), NULLHANDLE);
        check("thrown in a find-word hook, caught around WinDrawText", caught == 18);
        check("-> the next WinDrawText breaks the line itself", WinDrawText(hps, 14, text, &rc, 0, 0, DT_WORDBREAK) == 4);
        WinReleasePS(hps);
    }

    // Owner drawing: the button's owner is asked from the message loop.
    HWND button = WinCreateWindow(client, WC_BUTTON, "", WS_VISIBLE | BS_USERBUTTON, 10, 10, 40, 20, client, HWND_TOP,
                                  ID_BUTTON, NULL, NULL);
    caught = 0;
    guards_ended = 0;
    throw_paint = true;
    WinInvalidateRect(frame, NULL, TRUE);
    try {
        drain(hab, &caught, 50);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    throw_paint = false;
    check("thrown in an owner's BN_PAINT, caught around the message loop", button != NULLHANDLE && caught == 16 && guards_ended == 1);
    paints = 0;
    WinInvalidateRect(frame, NULL, TRUE);
    drain(hab, &paints, 50);
    check("-> the owner is asked again at the next paint", paints >= 1);
    WinDestroyWindow(button);
}

// A hook as WinSetHook takes it (through a function type any converts to).
static PFN hook_pfn() { return reinterpret_cast<PFN>(reinterpret_cast<void (*)()>(filter_hook)); }

// std::terminate's handler: says so on the output the tests read.
static void ended()
{
    std::printf("cxx_callback_test: std::terminate\n");
    std::fflush(stdout);
    std::abort();
}

int main(int argc, char **argv)
{
    bool refused = argc > 1 && std::strcmp(argv[1], "refused") == 0;
    HAB hab = WinInitialize(0);
    HMQ hmq = WinCreateMsgQueue(hab, 0);
    WinRegisterClass(hab, "CxxCallback", client_proc, 0, 0);
    ULONG flags = FCF_TITLEBAR | FCF_SIZEBORDER;
    HWND client = NULLHANDLE;
    HWND frame = WinCreateStdWindow(HWND_DESKTOP, 0, &flags, "CxxCallback", "cxx_callback_test", 0, NULLHANDLE, 1, &client);
    check("the window made", frame != NULLHANDLE && client != NULLHANDLE);

    WinSetWindowPos(frame, HWND_TOP, 0, 0, 600, 400, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE);

    if (refused) {
        std::set_terminate(ended);
        // A drag over the program's own window: the session's script
        // moves the pointer, and the client is sent DM_DRAGOVER.
        DRAGITEM di;
        DRAGIMAGE img;
        PDRAGINFO pdi = DrgAllocDraginfo(1);
        std::memset(&di, 0, sizeof di);
        di.hwndItem = client;
        di.ulItemID = 1;
        di.hstrType = DrgAddStrHandle("Plain Text");
        di.hstrRMF = DrgAddStrHandle("<DRM_SHAREDMEM,DRF_TEXT>");
        di.hstrContainerName = DrgAddStrHandle("C:\\");
        di.hstrSourceName = DrgAddStrHandle("a.txt");
        di.hstrTargetName = DrgAddStrHandle("a.txt");
        di.fsSupportedOps = DO_COPYABLE | DO_MOVEABLE;
        DrgSetDragitem(pdi, &di, sizeof di, 0);
        pdi->hwndSource = client;
        std::memset(&img, 0, sizeof img);
        img.cb = sizeof img;
        img.hImage = WinQuerySysPointer(HWND_DESKTOP, SPTR_FILE, FALSE);
        img.fl = DRG_ICON;
        try {
            DrgDrag(client, pdi, &img, 1, VK_ENDDRAG, NULL);
        } catch (const Thrown &) {
            std::printf("cxx_callback_test: FAIL caught around DrgDrag\n");
            return 1;
        }
        std::printf("cxx_callback_test: FAIL DrgDrag returned\n");
        return 1;
    }

    // Thrown in a procedure WinSendMsg called.
    int caught = 0;
    guards_ended = 0;
    try {
        WinSendMsg(client, UM_THROW, MPFROMLONG(1), 0);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    check("thrown in a window procedure, caught around WinSendMsg", caught == 1);
    check("the procedure's destructor ran", guards_ended == 1);

    // Thrown in a procedure WinDispatchMsg called.
    caught = 0;
    WinPostMsg(client, UM_THROW, MPFROMLONG(2), 0);
    QMSG qmsg;
    bool got = WinGetMsg(hab, &qmsg, client, UM_THROW, UM_THROW);
    try {
        if (got) WinDispatchMsg(hab, &qmsg);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    check("thrown in a window procedure, caught around WinDispatchMsg", got && caught == 2);

    // Caught inside an outer procedure: its own WinSendMsg returns as usual.
    check("caught in an outer procedure, which returns its result", LONGFROMMR(WinSendMsg(client, UM_NESTED, 0, 0)) == 42);
    check("a send after them returns its result", LONGFROMMR(WinSendMsg(client, UM_PLAIN, 0, 0)) == 7);

    // Thrown in a hook WinCallMsgFilter called.
    caught = 0;
    guards_ended = 0;
    check("the message-filter hook set", WinSetHook(hab, hmq, HK_MSGFILTER, hook_pfn(), NULLHANDLE));
    std::memset(&qmsg, 0, sizeof qmsg);
    try {
        WinCallMsgFilter(hab, &qmsg, 3);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    check("thrown in a hook, caught around WinCallMsgFilter", caught == 3 && guards_ended == 1);
    // Leaving the hook's chain ended the thread's time in its hooks: the
    // hook is called again (a thread inside a hook calls none).
    caught = 0;
    try {
        WinCallMsgFilter(hab, &qmsg, 4);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    check("the hook called again after a throw out of it", caught == 4);
    WinReleaseHook(hab, hmq, HK_MSGFILTER, hook_pfn(), NULLHANDLE);
    check("no hook: WinCallMsgFilter returns FALSE", !WinCallMsgFilter(hab, &qmsg, 3));

    work_left_checks(hab, hmq, frame, client);

    // The unwinder's calls outside every call into the program.
    ULONG eip = 0, esp = 0;
    check("WrpQueryCallbackCaller outside a callback: ERROR_INVALID_PARAMETER",
          WrpQueryCallbackCaller(0x1000, &eip, &esp) == ERROR_INVALID_PARAMETER);
    check("WrpLeaveCallback outside a callback: ERROR_INVALID_PARAMETER", WrpLeaveCallback(0x1000) == ERROR_INVALID_PARAMETER);

    // A DLL whose initialization throws: caught around DosLoadModule,
    // which leaves no handle.
#if defined(__x86_64__)
    static const char init_dll[] = "CBINITWE";
#else
    static const char init_dll[] = "CBINIT";
#endif
    HMODULE hmod = 0x5555;
    char fail[64] = "";
    int from_init = 0;
    try {
        DosLoadModule(fail, sizeof fail, init_dll, &hmod);
    } catch (int v) {
        from_init = v;
    }
    check("thrown in a DLL's _DLL_InitTerm, caught around DosLoadModule", from_init == 7);
    check("-> no module handle", hmod == NULLHANDLE);

    // A DLL whose termination throws: caught around DosFreeModule; the
    // module is gone all the same.
#if defined(__x86_64__)
    static const char term_dll[] = "CBTERMWE";
#else
    static const char term_dll[] = "CBTERM";
#endif
    HMODULE hterm = NULLHANDLE;
    int from_term = 0;
    if (DosLoadModule(fail, sizeof fail, term_dll, &hterm) == NO_ERROR) {
        try {
            DosFreeModule(hterm);
        } catch (int v) {
            from_term = v;
        }
    }
    check("thrown in a DLL's termination, caught around DosFreeModule", from_term == 8);
    HMODULE again = NULLHANDLE;
    check("-> the module freed", DosQueryModuleHandle(term_dll, &again) == ERROR_MOD_NOT_FOUND
                                 && DosFreeModule(hterm) == ERROR_INVALID_HANDLE);

    // Thrown in WM_DESTROY: caught around WinDestroyWindow, the rest of
    // the destruction carried out without more calls.
    caught = 0;
    guards_ended = 0;
    throw_destroy = true;
    try {
        WinDestroyWindow(frame);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    throw_destroy = false;
    check("thrown in WM_DESTROY, caught around WinDestroyWindow", caught == 9 && guards_ended == 1);
    check("-> the frame and its client gone", !WinIsWindow(hab, frame) && !WinIsWindow(hab, client));
    check("-> WinDestroyWindow on it again: FALSE", !WinDestroyWindow(frame));
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    std::printf("cxx_callback_test: done %d/%d\n", passed, total);
    return passed == total ? 0 : 1;
}
