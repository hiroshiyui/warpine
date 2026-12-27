// SPDX-License-Identifier: GPL-3.0-or-later
// samples/cxx_callback_test, argument "pair" - exceptions in drags, in
// sends between programs and in tracking (round eighty-one). The program
// starts itself again ("pair-child"); the session's script presses button 2
// in the left window and moves to the right one, again and again, and drags
// a little with button 1 in between:
//   - a throw in the source's own DM_DRAGOVER is caught around DrgDrag, and
//     the window hears DM_DRAGLEAVE later, its DRAGINFO still to be read;
//   - one in the other program's DM_DRAGOVER is caught around that
//     program's message loop, and is no drop;
//   - one in a message the other program sends while DrgDrag waits for it
//     is caught around DrgDrag, and the other program hears DM_DRAGLEAVE;
//   - then a drag drops as ever;
//   - a message of the other program's that throws in a message box's loop,
//     and one that throws while this program's own send waits;
//   - a throw in a message filter of WinTrackRect's loop;
//   - a program ended in the middle of its drag: the window under it hears
//     DM_DRAGLEAVE.
#include "cxx_callback_test.h"
#include <cstdio>
#include <cstring>

static const char SHARED[] = "\\SHAREMEM\\CXXPAIR";
static const ULONG UM_CALL_BACK = WM_USER + 20;   // sends the sender UM_THROW, returns 42
static const int WAIT_MS = 9000, STEP_MS = 10;
static const int CHILD_MS = 60000;   // how long the second program lives at most
static const LONG WIDTH = 300, HEIGHT = 300;

// What the two programs tell each other.
struct Shared {
    HWND parent, child, child_frame;
    volatile LONG ready, stop;
    volatile LONG throw_over;      // the child's DM_DRAGOVER throws this once
    volatile LONG throw_back;      // it sends the source UM_THROW with this once
    volatile LONG send_throw;      // the child's loop sends the parent UM_THROW with this once
    volatile LONG child_source;    // the child drags
    volatile LONG caught, overs, leaves, drops, sends_back, dragging;
};

static Shared *sh;
static HAB hab;
static bool is_child;
static HWND frame, client;
static PID child_pid;
static LONG own_throw, end_child, end_result, own_overs, own_leaves, leave_items;
static LONG begins, tracks;
static bool drag_wanted, track_wanted;
// The last drag: what came of it.
static LONG drags, drag_caught, drag_freed, leaves_at_catch;
static HWND drag_target;
static LONG track_caught;
static BOOL track_result;

static LONG take(volatile LONG *n) { LONG v = *n; *n = 0; return v; }

static void drag()
{
    static char type[] = "Plain Text", rmf[] = "<DRM_SHAREDMEM,DRF_TEXT>", dir[] = "C:\\", name[] = "a.txt";
    DRAGITEM di;
    DRAGIMAGE img;
    PDRAGINFO pdi = DrgAllocDraginfo(1);
    std::memset(&di, 0, sizeof di);
    di.hwndItem = client;
    di.ulItemID = 1;
    di.hstrType = DrgAddStrHandle(type);
    di.hstrRMF = DrgAddStrHandle(rmf);
    di.hstrContainerName = DrgAddStrHandle(dir);
    di.hstrSourceName = DrgAddStrHandle(name);
    di.hstrTargetName = DrgAddStrHandle(name);
    di.fsSupportedOps = DO_COPYABLE | DO_MOVEABLE;
    DrgSetDragitem(pdi, &di, sizeof di, 0);
    std::memset(&img, 0, sizeof img);
    img.cb = sizeof img;
    img.hImage = WinQuerySysPointer(HWND_DESKTOP, SPTR_FILE, FALSE);
    img.fl = DRG_ICON;
    drag_caught = 0;
    drag_target = (HWND)1;
    try {
        drag_target = DrgDrag(client, pdi, &img, 1, VK_ENDDRAG, NULL);
    } catch (const Thrown &t) {
        drag_caught = t.code;
    }
    leaves_at_catch = own_leaves;
    DrgDeleteDraginfoStrHandles(pdi);
    drag_freed = DrgFreeDraginfo(pdi);
    drags++;
}

static BOOL EXPENTRY track_hook(HAB, PQMSG, ULONG msgf)
{
    if (msgf != MSGF_TRACK) return FALSE;
    Guard g;
    throw Thrown{35};
}

static void track()
{
    TRACKINFO ti;
    std::memset(&ti, 0, sizeof ti);
    ti.cxBorder = ti.cyBorder = 1;
    ti.cxGrid = ti.cyGrid = ti.cxKeyboard = ti.cyKeyboard = 1;
    ti.rclTrack = { 50, 50, 90, 90 };
    ti.rclBoundary = { 0, 0, WIDTH, HEIGHT };
    ti.ptlMinTrackSize = { 1, 1 };
    ti.ptlMaxTrackSize = { WIDTH, HEIGHT };
    ti.fs = TF_MOVE;
    track_caught = 0;
    track_result = FALSE;
    try {
        track_result = WinTrackRect(client, NULLHANDLE, &ti);
    } catch (const Thrown &t) {
        track_caught = t.code;
    }
    tracks++;
}

static MRESULT EXPENTRY pair_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    switch (msg) {
    case UM_THROW: {
        Guard g;
        throw Thrown{(int)LONGFROMMP(mp1)};
    }
    case UM_PLAIN:
        return MRFROMLONG(7);
    case UM_CALL_BACK:
        WinSendMsg(sh->parent, UM_THROW, mp1, 0);
        sh->sends_back++;
        return MRFROMLONG(42);
    case WM_BEGINDRAG:
        begins++;
        if (is_child ? take(&sh->child_source) != 0 : drag_wanted) {
            drag_wanted = false;
            drag();
        }
        return (MRESULT)TRUE;
    case WM_BUTTON1DOWN:
        if (!track_wanted) break;
        track_wanted = false;
        track();
        return (MRESULT)TRUE;
    case DM_DRAGOVER:
        if (!is_child) {
            own_overs++;
            // While its program waits for this window's answer, so that
            // the DM_DRAGLEAVE cannot be its own.
            if (end_child != 0) { end_child = 0; end_result = DosKillProcess(DKP_PROCESS, child_pid) == NO_ERROR; }
            LONG code = own_throw;
            own_throw = 0;
            if (code != 0) {
                Guard g;
                throw Thrown{(int)code};
            }
            return MRFROM2SHORT(DOR_NODROP, DO_COPY);
        }
        sh->overs++;
        if (LONG code = take(&sh->throw_over)) {
            Guard g;
            throw Thrown{(int)code};
        }
        if (LONG code = take(&sh->throw_back)) {
            WinSendMsg(sh->parent, UM_THROW, MPFROMLONG(code), 0);
            sh->sends_back++;
        }
        return MRFROM2SHORT(DOR_DROP, DO_COPY);
    case DM_DRAGLEAVE:
        if (is_child) {
            sh->leaves++;
        } else {
            // Its item count, read where it lies: the source has freed it.
            leave_items = ((PDRAGINFO)PVOIDFROMMP(mp1))->cditem;
            own_leaves++;
        }
        return 0;
    case DM_DROP:
        if (is_child) sh->drops++;
        DrgFreeDraginfo((PDRAGINFO)PVOIDFROMMP(mp1));
        return 0;
    case WM_PAINT: {
        RECTL rc;
        HPS hps = WinBeginPaint(hwnd, NULLHANDLE, &rc);
        WinFillRect(hps, &rc, CLR_WHITE);
        WinEndPaint(hps);
        return 0;
    }
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

// Handle messages until `until()`, at most `ms`; whether it came. What a
// message throws is noted for the other program.
template <typename F> static bool pump(F until, int ms = WAIT_MS)
{
    QMSG q;
    for (int waited = 0; !until(); waited += STEP_MS) {
        if (waited >= ms) return false;
        try {
            while (WinPeekMsg(hab, &q, NULLHANDLE, 0, 0, PM_REMOVE)) WinDispatchMsg(hab, &q);
        } catch (const Thrown &t) {
            sh->caught = t.code;
        }
        DosSleep(STEP_MS);
    }
    return true;
}

static bool make_window(LONG x)
{
    ULONG flags = FCF_TITLEBAR | FCF_SIZEBORDER;
    WinRegisterClass(hab, "CxxPair", pair_proc, 0, 0);
    frame = WinCreateStdWindow(HWND_DESKTOP, 0, &flags, "CxxPair", is_child ? "pair-child" : "pair", 0, NULLHANDLE, 1, &client);
    return frame != NULLHANDLE && WinSetWindowPos(frame, HWND_TOP, x, 100, WIDTH, HEIGHT, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ZORDER);
}


static bool start_child()
{
    PTIB tib;
    PPIB pib;
    char me[CCHMAXPATH], args[CCHMAXPATH + 16];
    RESULTCODES res;
    DosGetInfoBlocks(&tib, &pib);
    if (DosQueryModuleName(pib->pib_hmte, sizeof me, me) != NO_ERROR) return false;
    std::memset(args, 0, sizeof args);
    std::strcpy(args, me);
    std::strcpy(args + std::strlen(me) + 1, "pair-child");
    if (DosExecPgm(NULL, 0, EXEC_ASYNC, args, NULL, &res, me) != NO_ERROR) return false;
    child_pid = res.codeTerminate;
    return true;
}

static void child_main()
{
    if (!make_window(500)) return;
    sh->child = client;
    sh->child_frame = frame;
    sh->ready = 1;
    pump([] {
        if (LONG code = take(&sh->send_throw)) {
            WinSendMsg(sh->parent, UM_THROW, MPFROMLONG(code), 0);
            sh->sends_back++;
        }
        return sh->stop != 0;
    }, CHILD_MS);
    WinDestroyWindow(frame);
}

static bool drag_once()
{
    LONG before = drags;
    drag_wanted = true;
    return pump([before] { return drags != before; });
}

static void drag_checks()
{
    own_throw = 30;
    guards_ended = 0;
    bool came = drag_once();
    check("thrown in the source's DM_DRAGOVER, caught around DrgDrag", came && drag_caught == 30 && guards_ended == 1);
    check("-> no DM_DRAGLEAVE yet, the DRAGINFO freed, no drag", leaves_at_catch == 0 && drag_freed && DrgQueryDragStatus() == 0);
    check("-> DM_DRAGLEAVE later, once, the DRAGINFO still there", pump([] { return own_leaves != 0; }) && own_leaves == 1 && leave_items == 1);

    sh->throw_over = 31;
    came = drag_once();
    check("thrown in another program's DM_DRAGOVER, caught in its message loop", came && pump([] { return sh->caught != 0; }) && sh->caught == 31);
    check("-> for the source a window that takes no drop", drag_caught == 0 && drag_target == NULLHANDLE && sh->drops == 0);

    sh->leaves = 0;
    sh->throw_back = 32;
    came = drag_once();
    check("thrown in a message the target sent the source, caught around DrgDrag", came && drag_caught == 32 && drag_freed);
    check("-> the target's send returns, and it hears DM_DRAGLEAVE", pump([] { return sh->sends_back == 1 && sh->leaves == 1; }));

    came = drag_once();
    check("-> the next drag drops on it", came && drag_target == sh->child && pump([] { return sh->drops == 1; }));
}

static void send_checks()
{
    int caught = 0;
    sh->sends_back = 0;
    sh->send_throw = 33;
    try {
        WinMessageBox(HWND_DESKTOP, frame, "text", "title", 0, MB_OK);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    check("thrown in another program's message in a message box's loop, caught around it", caught == 33 && WinIsWindowEnabled(frame));
    check("-> the other program's send returns", pump([] { return sh->sends_back == 1; }));

    caught = 0;
    try {
        WinSendMsg(sh->child, UM_CALL_BACK, MPFROMLONG(34), 0);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    check("thrown in a message run while a send to another program waits, caught around it", caught == 34);
    check("-> the other program goes on", pump([] { return sh->sends_back == 2; }));
    check("-> and answers the next send, not the one given up", LONGFROMMR(WinSendMsg(sh->child, UM_PLAIN, 0, 0)) == 7);
}

static bool track_once()
{
    LONG before = tracks;
    track_wanted = true;
    return pump([before] { return tracks != before; });
}

static void track_checks(HMQ hmq)
{
    WinSetHook(hab, hmq, HK_MSGFILTER, as_pfn(track_hook), NULLHANDLE);
    bool came = track_once();
    WinReleaseHook(hab, hmq, HK_MSGFILTER, as_pfn(track_hook), NULLHANDLE);
    check("thrown in a message filter of WinTrackRect, caught around it", came && track_caught == 35);
    check("-> nothing holds the pointer", WinQueryCapture(HWND_DESKTOP) == NULLHANDLE);
    came = track_once();
    check("-> the next WinTrackRect tracks", came && track_caught == 0 && track_result);
}

static void ended_source_checks()
{
    // The windows change places: the script's drag starts in the child's.
    WinSetWindowPos(sh->child_frame, HWND_TOP, 100, 100, 0, 0, SWP_MOVE | SWP_ZORDER);
    WinSetWindowPos(frame, HWND_TOP, 500, 100, 0, 0, SWP_MOVE | SWP_ZORDER);
    own_overs = own_leaves = leave_items = 0;
    end_child = 1;
    sh->child_source = 1;
    bool over = pump([] { return own_overs != 0; });
    check("the other program drags over this one's window", over);
    check("-> it is ended while it waits for the answer", end_result != 0);
    check("-> the window hears DM_DRAGLEAVE", pump([] { return own_leaves != 0; }) && own_leaves == 1);
    // The pointer is nobody's again.
    WinSetWindowPos(frame, HWND_TOP, 100, 100, 0, 0, SWP_MOVE | SWP_ZORDER);
    LONG before = begins;
    check("-> the next WM_BEGINDRAG comes", pump([before] { return begins != before; }));
}

int two_programs(bool child)
{
    is_child = child;
    hab = WinInitialize(0);
    HMQ hmq = WinCreateMsgQueue(hab, 0);
    if (child) {
        if (DosGetNamedSharedMem((PPVOID)&sh, SHARED, PAG_READ | PAG_WRITE) == NO_ERROR) child_main();
        WinDestroyMsgQueue(hmq);
        WinTerminate(hab);
        return 0;
    }
    check("the shared memory and the window", DosAllocSharedMem((PPVOID)&sh, SHARED, sizeof(Shared), PAG_COMMIT | PAG_READ | PAG_WRITE) == NO_ERROR
                                              && make_window(100));
    sh->parent = client;
    bool started = start_child() && pump([] { return sh->ready != 0; });
    check("the second program", started);
    if (started) {
        drag_checks();
        send_checks();
        track_checks(hmq);
        ended_source_checks();
        sh->stop = 1;
    }
    WinDestroyWindow(frame);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    return done();
}
