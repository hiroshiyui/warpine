// SPDX-License-Identifier: GPL-3.0-or-later
// samples/cxx_callback_test - exceptions thrown in a container's sort and
// filter functions, in a dialog within a dialog, in a system-modal box's
// loop, and in an owner's WM_MEASUREITEM and WM_DRAWITEM; and a thread that
// ends inside a dialog's procedure (round eighty-one). Each is caught
// around the API, and what the API does next works.
#include "cxx_callback_test.h"
#include <cstring>

// ── A container's functions ─────────────────────────────────────────────

static SHORT EXPENTRY throwing_sort(PRECORDCORE, PRECORDCORE, PVOID)
{
    Guard g;
    throw Thrown{20};
}

static SHORT EXPENTRY by_text(PRECORDCORE a, PRECORDCORE b, PVOID)
{
    return (SHORT)std::strcmp((const char *)a->pszIcon, (const char *)b->pszIcon);
}

static BOOL EXPENTRY throwing_filter(PRECORDCORE, PVOID)
{
    Guard g;
    throw Thrown{21};
}

static BOOL EXPENTRY not_b(PRECORDCORE r, PVOID) { return r->pszIcon[0] != 'b'; }

template <typename F> static MPARAM fn_param(F *f) { return MPFROMP(reinterpret_cast<PVOID>(as_pfn(f))); }

static char text_c[] = "c", text_a[] = "a", text_b[] = "b";

static bool first_is(HWND cnr, const char *text)
{
    PRECORDCORE r = (PRECORDCORE)PVOIDFROMMR(WinSendMsg(cnr, CM_QUERYRECORD, 0, MPFROM2SHORT(CMA_FIRST, CMA_ITEMORDER)));
    return r != NULL && r != (PRECORDCORE)-1 && std::strcmp((const char *)r->pszIcon, text) == 0;
}

static void container_checks(HWND client)
{
    HWND cnr = WinCreateWindow(client, WC_CONTAINER, "", 0, 0, 0, 100, 100, client, HWND_TOP, 21, NULL, NULL);
    PRECORDCORE first = (PRECORDCORE)PVOIDFROMMR(WinSendMsg(cnr, CM_ALLOCRECORD, 0, MPFROMSHORT(3)));
    PSZ texts[] = { (PSZ)text_c, (PSZ)text_a, (PSZ)text_b };
    PRECORDCORE r = first;
    for (int i = 0; i < 3 && r != NULL; i++, r = r->preccNextRecord) r->pszIcon = texts[i];
    RECORDINSERT ins;
    std::memset(&ins, 0, sizeof ins);
    ins.cb = sizeof ins;
    ins.pRecordOrder = (PRECORDCORE)CMA_END;
    ins.zOrder = CMA_TOP;
    ins.cRecordsInsert = 3;
    bool made = first != NULL && LONGFROMMR(WinSendMsg(cnr, CM_INSERTRECORD, MPFROMP(first), MPFROMP(&ins))) == 3;

    int caught = 0;
    guards_ended = 0;
    try {
        WinSendMsg(cnr, CM_SORTRECORD, fn_param(throwing_sort), 0);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    check("thrown in a container's sort function, caught around CM_SORTRECORD", made && caught == 20 && guards_ended == 1);
    check("-> the records in their order", first_is(cnr, "c"));
    check("-> the next CM_SORTRECORD sorts them", WinSendMsg(cnr, CM_SORTRECORD, fn_param(by_text), 0) && first_is(cnr, "a"));

    caught = 0;
    try {
        WinSendMsg(cnr, CM_FILTER, fn_param(throwing_filter), 0);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    check("thrown in a container's filter function, caught around CM_FILTER", caught == 21);
    check("-> no record is filtered, and the next CM_FILTER works",
          !(first->flRecordAttr & CRA_FILTERED) && WinSendMsg(cnr, CM_FILTER, fn_param(not_b), 0));
    WinDestroyWindow(cnr);
}

// ── Modal loops ─────────────────────────────────────────────────────────

static const ULONG UM_OPEN = WM_USER + 10;   // the outer dialog opens the inner one
static const ULONG UM_END = WM_USER + 11;    // the thread ends
static HWND outer_dlg, inner_dlg, ending_dlg;

static MRESULT EXPENTRY inner_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_INITDLG) {
        inner_dlg = hwnd;
        WinPostMsg(hwnd, UM_THROW, 0, 0);
    }
    if (msg == UM_THROW) {
        Guard g;
        throw Thrown{22};
    }
    return WinDefDlgProc(hwnd, msg, mp1, mp2);
}

static MRESULT EXPENTRY outer_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_INITDLG) {
        outer_dlg = hwnd;
        WinPostMsg(hwnd, UM_OPEN, 0, 0);
    }
    if (msg == UM_OPEN) {
        Guard g;
        WinDlgBox(HWND_DESKTOP, hwnd, inner_proc, NULLHANDLE, ID_DLG, NULL);
        return 0;
    }
    return WinDefDlgProc(hwnd, msg, mp1, mp2);
}

static MRESULT EXPENTRY ending_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_INITDLG) {
        ending_dlg = hwnd;
        WinPostMsg(hwnd, UM_END, 0, 0);
    }
    if (msg == UM_END) DosExit(EXIT_THREAD, 0);
    return WinDefDlgProc(hwnd, msg, mp1, mp2);
}

static volatile bool dlgbox_returned;

static VOID APIENTRY ending_thread(ULONG_PTR)
{
    HAB hab = WinInitialize(0);
    HMQ hmq = WinCreateMsgQueue(hab, 0);
    WinDlgBox(HWND_DESKTOP, HWND_DESKTOP, ending_proc, NULLHANDLE, ID_DLG, NULL);
    dlgbox_returned = true;
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
}

static void modal_checks(HAB hab, HWND frame, HWND client)
{
    int caught = 0;
    guards_ended = 0;
    try {
        WinDlgBox(HWND_DESKTOP, frame, outer_proc, NULLHANDLE, ID_DLG, NULL);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    check("thrown in a dialog opened by a dialog, caught around the outer WinDlgBox", caught == 22 && guards_ended == 2);
    check("-> both dialogs gone, the owner enabled", outer_dlg != NULLHANDLE && inner_dlg != NULLHANDLE && !WinIsWindow(hab, outer_dlg)
                                                     && !WinIsWindow(hab, inner_dlg) && WinIsWindowEnabled(frame));

    HWND other = WinCreateWindow(HWND_DESKTOP, WC_FRAME, "", 0, 0, 0, 50, 50, NULLHANDLE, HWND_TOP, 24, NULL, NULL);
    caught = 0;
    WinPostMsg(client, UM_THROW, MPFROMLONG(23), 0);
    try {
        WinMessageBox(HWND_DESKTOP, frame, "text", "title", 0, MB_OK | MB_SYSTEMMODAL);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    check("thrown in a system-modal box's loop, caught around WinMessageBox", caught == 23);
    check("-> every window is enabled again", other != NULLHANDLE && WinIsWindowEnabled(other) && WinIsWindowEnabled(frame));
    WinDestroyWindow(other);

    TID tid = 0;
    APIRET rc = DosCreateThread(&tid, ending_thread, 0, CREATE_READY | STACK_COMMITTED, 65536);
    if (rc == NO_ERROR) DosWaitThread(&tid, DCWW_WAIT);
    check("a thread that ends in a dialog's procedure: WinDlgBox does not return", rc == NO_ERROR && !dlgbox_returned);
    check("-> its dialog is gone", ending_dlg != NULLHANDLE && !WinIsWindow(hab, ending_dlg));
}

// ── An owner's messages ─────────────────────────────────────────────────

static const ULONG ID_LIST = 22;
static bool throw_measure, throw_draw;
static int measured, drawn;

static MRESULT EXPENTRY owner_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_MEASUREITEM) {
        measured++;
        if (throw_measure) {
            Guard g;
            throw Thrown{24};
        }
        return MRFROMLONG(16);
    }
    if (msg == WM_DRAWITEM) {
        drawn++;
        if (throw_draw) {
            Guard g;
            throw Thrown{25};
        }
        return (MRESULT)FALSE;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

// Dispatch what waits, up to a second, until `*seen`.
static void dispatch_until(HAB hab, const int *seen)
{
    QMSG q;
    for (int i = 0; i < 50 && *seen == 0; i++) {
        while (WinPeekMsg(hab, &q, NULLHANDLE, 0, 0, PM_REMOVE)) WinDispatchMsg(hab, &q);
        if (*seen == 0) DosSleep(20);
    }
}

static void owner_checks(HAB hab, HWND client)
{
    WinRegisterClass(hab, "CxxOwner", owner_proc, 0, 0);
    HWND owner = WinCreateWindow(client, "CxxOwner", "", WS_VISIBLE, 10, 10, 200, 200, client, HWND_TOP, 23, NULL, NULL);
    HWND list = NULLHANDLE;
    int caught = 0;
    throw_measure = true;
    try {
        list = WinCreateWindow(owner, WC_LISTBOX, "", WS_VISIBLE | LS_OWNERDRAW, 0, 0, 150, 150, owner, HWND_TOP, ID_LIST, NULL, NULL);
        WinSendMsg(list, LM_INSERTITEM, MPFROMSHORT(LIT_END), MPFROMP("one"));
        dispatch_until(hab, &caught);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    throw_measure = false;
    check("thrown in an owner's WM_MEASUREITEM, caught", caught == 24 && measured > 0);
    if (list == NULLHANDLE) list = WinWindowFromID(owner, ID_LIST);
    WinSendMsg(list, LM_INSERTITEM, MPFROMSHORT(LIT_END), MPFROMP("two"));
    check("-> the list box takes items", list != NULLHANDLE && LONGFROMMR(WinSendMsg(list, LM_QUERYITEMCOUNT, 0, 0)) >= 1);

    caught = 0;
    throw_draw = true;
    WinInvalidateRect(list, NULL, TRUE);
    try {
        dispatch_until(hab, &caught);
    } catch (const Thrown &t) {
        caught = t.code;
    }
    throw_draw = false;
    check("thrown in an owner's WM_DRAWITEM, caught around the message loop", caught == 25);
    drawn = 0;
    WinInvalidateRect(list, NULL, TRUE);
    dispatch_until(hab, &drawn);
    check("-> the owner is asked again at the next paint", drawn > 0);
    WinDestroyWindow(owner);
}

void more_checks(HAB hab, HWND frame, HWND client)
{
    container_checks(client);
    modal_checks(hab, frame, client);
    owner_checks(hab, client);
}
