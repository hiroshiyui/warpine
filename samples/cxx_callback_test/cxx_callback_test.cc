// SPDX-License-Identifier: GPL-3.0-or-later
// samples/cxx_callback_test - C++ exceptions through Warpine's calls into
// the program (ADR-0207): thrown in a window procedure or a hook, caught by
// the code that called the API (WinSendMsg, WinDispatchMsg,
// WinCallMsgFilter), destructors of the frames between run, and Warpine's
// calls go on as before. An exception thrown in WM_DESTROY is caught
// around WinDestroyWindow, the windows gone (ADR-0207 addendum
// 2026-12-18, the third). With the argument "refused", an exception thrown
// in a message-control hook (whose API, WinSetMsgInterest, has work left)
// ends the program through std::terminate. An exception thrown in a DLL's
// initialization (cbinit.cc) is caught around DosLoadModule, which gives
// no handle (ADR-0207 addendum 2026-12-18); one thrown in a DLL's
// termination (cbterm.cc) around DosFreeModule, the module gone (second
// addendum of 2026-12-18).
#include <os2.h>
#include <cstdio>
#include <cstring>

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
static bool throw_destroy;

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
        return MRFROMLONG(7);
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
// still to set, so an exception may not leave it.
static BOOL EXPENTRY control_hook(HAB, LONG, HWND, PCSZ, ULONG, LONG, PBOOL)
{
    std::printf("cxx_callback_test: throwing from a message-control hook\n");
    std::fflush(stdout);
    throw Thrown{10};
}

// A hook as WinSetHook takes it (through a function type any converts to).
static PFN hook_pfn() { return reinterpret_cast<PFN>(reinterpret_cast<void (*)()>(filter_hook)); }
static PFN control_pfn() { return reinterpret_cast<PFN>(reinterpret_cast<void (*)()>(control_hook)); }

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

    if (refused) {
        WinSetHook(hab, hmq, HK_MSGCONTROL, control_pfn(), NULLHANDLE);
        try {
            WinSetMsgInterest(client, SMIM_ALL, SMI_NOINTEREST);
        } catch (const Thrown &) {
            std::printf("cxx_callback_test: FAIL caught around WinSetMsgInterest\n");
            return 1;
        }
        std::printf("cxx_callback_test: FAIL WinSetMsgInterest returned\n");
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
