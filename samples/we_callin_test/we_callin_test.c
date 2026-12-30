/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_callin_test - the calls Warpine makes into a WE program that no
 * other WE sample checks (round thirty; the table of them all is
 * src/loader/we_calls_in.rs). Each is a System V call into 64-bit code
 * with its structures at the program's width:
 *   - WM_MINMAXFRAME with its SWP, from WinSetWindowPos and from
 *     WinSetMultWindowPos;
 *   - WM_QUERYFRAMECTLCOUNT / WM_FORMATFRAME to a subclassed frame, with
 *     the SWP array and the client's RECTL;
 *   - WM_PRESPARAMCHANGED, and a message through WinSendDlgItemMsg with
 *     its MPARAMs whole;
 *   - the help hook (five arguments, a RECTL), the message-control hook
 *     (seven arguments: the seventh on the stack, a class name and a
 *     place for its answer), a message dispatched by interest
 *     (SMI_AUTODISPATCH), the journal-playback hook filling a 64-bit QMSG,
 *     and the seven hook kinds Warpine calls for no program, refused;
 *   - WM_DDE_INITIATE and WM_DDE_INITIATEACK with a DDEINIT at 64 bits
 *     (the names' pointers of 8 bytes, the conversation context);
 *   - a notebook's BKN_PAGESELECTED with its PAGESELECTNOTIFY, and a
 *     user button's BN_PAINT with its USERBUTTON.
 * Each check prints an ok / FAIL line through DosWrite, then "done N/M". */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#include <os2.h>
#include <string.h>

#define WIDE_MP1 ((MPARAM)0x123456789ABCULL)
#define WM_AUTO   (WM_USER + 30)
#define WM_NORMAL (WM_USER + 31)
#define ID_CHILD  77
#define ID_BOOK   78
#define ID_BUTTON 79
#define HOOK(f) ((PFN)(void (*)(void))(f))
/* Three of the Toolkit's hook kinds the SDK's header does not declare
 * (their values: the Toolkit's pmwin.h). */
#ifndef HK_PLIST_ENTRY
#define HK_PLIST_ENTRY 9
#endif
#ifndef HK_PLIST_EXIT
#define HK_PLIST_EXIT 10
#endif
#ifndef HK_CALLHOOK
#define HK_CALLHOOK 13
#endif

static int passed, total;
static HAB hab;
static HWND frame, client;

static void say(const char *s)
{
    ULONG n;
    DosWrite(1, (PVOID)s, strlen(s), &n);
}

static void check(const char *what, int ok)
{
    total++;
    if (ok) passed++;
    say("we_callin_test: ");
    say(what);
    say(ok ? ": ok\n" : ": FAIL\n");
}

/* What the procedures saw. */
static int minmax_calls, minmax_ok, veto_next;
static ULONG minmax_fl;
static int pres_calls;
static ULONG pres_id;
static int dlg_item_ok;
static int auto_calls, typed;
static int initiate_ok, ack_ok;
static int select_calls, select_ok, paint_calls, paint_ok;
/* A deleted page's DELETENOTIFY: its data, pointer-sized (ADR-0214). */
static int delete_calls;
static ULONG_PTR deleted_data;
static ULONG page_cur, page_new;
static HWND book, button;

static MRESULT EXPENTRY client_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    switch (msg) {
    case WM_MINMAXFRAME: {
        PSWP swp = (PSWP)PVOIDFROMMP(mp1);
        minmax_calls++;
        minmax_fl = swp->fl;
        minmax_ok = swp->hwnd == frame && swp->cx > 0 && swp->cy > 0;
        if (veto_next) { veto_next = 0; return (MRESULT)TRUE; }
        return (MRESULT)FALSE;
    }
    case WM_AUTO:
        auto_calls++;
        return 0;
    case WM_CHAR:
        if ((SHORT1FROMMP(mp1) & KC_CHAR) && SHORT1FROMMP(mp2) == 'k') typed++;
        return (MRESULT)TRUE;
    case WM_DDE_INITIATE: {
        PDDEINIT init = (PDDEINIT)PVOIDFROMMP(mp2);
        initiate_ok = HWNDFROMMP(mp1) == hwnd && init != NULL && init->cb == sizeof(DDEINIT)
                      && strcmp((const char *)init->pszAppName, "Srv") == 0
                      && strcmp((const char *)init->pszTopic, "Sys") == 0
                      && init->offConvContext != 0 && DDEI_PCONVCONTEXT(init)->idCountry == 49
                      && DDEI_PCONVCONTEXT(init)->usCodepage == 850;
        WinDdeRespond(HWNDFROMMP(mp1), hwnd, (PCSZ)"Srv", (PCSZ)"Topic2", NULL);
        if (init != NULL) DosFreeMem(init);
        return 0;
    }
    case WM_DDE_INITIATEACK: {
        PDDEINIT init = (PDDEINIT)PVOIDFROMMP(mp2);
        ack_ok = HWNDFROMMP(mp1) == hwnd && init != NULL && init->cb == sizeof(DDEINIT)
                 && strcmp((const char *)init->pszAppName, "Srv") == 0
                 && strcmp((const char *)init->pszTopic, "Topic2") == 0 && init->offConvContext == 0;
        if (init != NULL) DosFreeMem(init);
        return (MRESULT)TRUE;
    }
    case WM_CONTROL:
        if (SHORT1FROMMP(mp1) == ID_BOOK && SHORT2FROMMP(mp1) == BKN_PAGESELECTED) {
            PPAGESELECTNOTIFY n = (PPAGESELECTNOTIFY)PVOIDFROMMP(mp2);
            select_calls++;
            select_ok = n != NULL && n->hwndBook == book;
            if (n != NULL) { page_cur = n->ulPageIdCur; page_new = n->ulPageIdNew; }
            return 0;
        }
        if (SHORT1FROMMP(mp1) == ID_BOOK && SHORT2FROMMP(mp1) == BKN_PAGEDELETED) {
            PDELETENOTIFY n = (PDELETENOTIFY)PVOIDFROMMP(mp2);
            if (n != NULL && n->hwndBook == book) { delete_calls++; deleted_data = n->ulAppPageData; }
            return 0;
        }
        if (SHORT1FROMMP(mp1) == ID_BUTTON && SHORT2FROMMP(mp1) == BN_PAINT) {
            PUSERBUTTON ub = (PUSERBUTTON)PVOIDFROMMP(mp2);
            paint_calls++;
            paint_ok = ub != NULL && ub->hwnd == button && ub->hps != NULLHANDLE;
            return 0;
        }
        break;
    case WM_ERASEBACKGROUND:
        return (MRESULT)TRUE;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

/* A child of the program's own class: its presentation parameters'
 * change, and a message sent to it by its identifier. */
static int adjust_ok, valid_ok, changed_ok, sized_ok;

static MRESULT EXPENTRY child_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    /* The child is asked and told where it goes, by structures below the
       caller's stack. */
    if (msg == WM_ADJUSTWINDOWPOS) {
        PSWP swp = (PSWP)PVOIDFROMMP(mp1);
        if (swp->x != 5) return (MRESULT)0; /* as it is made */
        adjust_ok = swp->hwnd == hwnd && swp->x == 5 && swp->y == 6 && swp->cx == 40 && swp->cy == 30
                    && swp->fl == (SWP_SIZE | SWP_MOVE);
        swp->cx = 50;
        return (MRESULT)0;
    }
    if (msg == WM_CALCVALIDRECTS) {
        PRECTL r = (PRECTL)PVOIDFROMMP(mp1);
        PSWP   swp = (PSWP)PVOIDFROMMP(mp2);
        valid_ok = r[0].xRight == 10 && r[0].yTop == 10 && r[1].xLeft == 5 && r[1].yBottom == 6
                   && r[1].xRight == 55 && r[1].yTop == 36 && swp->hwnd == hwnd && swp->cx == 50;
    }
    if (msg == WM_WINDOWPOSCHANGED) {
        PSWP swp = (PSWP)PVOIDFROMMP(mp1);
        changed_ok = swp[0].hwnd == hwnd && swp[0].fl == (SWP_SIZE | SWP_MOVE) && swp[0].cx == 50 && swp[1].cx == 10
                     && swp[1].x == 0;
    }
    if (msg == WM_SIZE) sized_ok = LONGFROMMP(mp1) == 0x000A000AUL && LONGFROMMP(mp2) == 0x001E0032UL;
    if (msg == WM_PRESPARAMCHANGED) {
        pres_calls++;
        pres_id = LONGFROMMP(mp1);
        return 0;
    }
    if (msg == WM_USER + 40) {
        dlg_item_ok = mp1 == WIDE_MP1 && LONGFROMMP(mp2) == 0x4040;
        return (MRESULT)0x1234567890ULL;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

/* The frame's subclass: Warpine asks it how many controls it lays out,
 * then has it lay them out. */
static PFNWP old_frame;
static int count_calls, format_calls, format_ok;
static LONG count_answer;

static MRESULT EXPENTRY frame_sub(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    MRESULT r = old_frame(hwnd, msg, mp1, mp2);
    if (msg == WM_QUERYFRAMECTLCOUNT) {
        count_calls++;
        count_answer = LONGFROMMR(r);
    } else if (msg == WM_FORMATFRAME) {
        PSWP swp = (PSWP)PVOIDFROMMP(mp1);
        PRECTL rc = (PRECTL)PVOIDFROMMP(mp2);
        LONG i, n = LONGFROMMR(r), found = 0;
        format_calls++;
        for (i = 0; swp != NULL && i < n; i++)
            if (swp[i].hwnd == client && swp[i].cx > 0 && swp[i].cy > 0) found = 1;
        format_ok = found && n == count_answer && (rc == NULL || rc->xRight >= rc->xLeft);
    }
    return r;
}

/* BOOL HelpHook(HAB, SHORT usMode, USHORT idTopic, USHORT idSubTopic,
 * PRECTL prcPosition). */
static int help_calls, help_ok;
static BOOL EXPENTRY help_hook(HAB h, LONG mode, ULONG topic, ULONG sub, PRECTL pos)
{
    (void)topic; (void)sub;
    help_calls++;
    help_ok = h == hab && (SHORT)mode == HLPM_FRAME && pos != NULL && pos->xRight > pos->xLeft && pos->yTop > pos->yBottom;
    return TRUE;                    /* taken: the Help Manager is not asked */
}

/* BOOL MsgControlHook(HAB, LONG idContext, HWND, PSZ pszClassname,
 * ULONG usMsgclass, LONG idControl, PBOOL fSuccess): seven arguments, the
 * seventh on the stack of a System V call. */
static int control_calls, control_ok, class_ok;
static BOOL EXPENTRY control_hook(HAB h, LONG context, HWND hwnd, PSZ cls, ULONG msgclass, LONG control, PBOOL success)
{
    control_calls++;
    if (context == MCHK_MSGINTEREST)
        control_ok = h == hab && hwnd == client && msgclass == WM_AUTO && control == SMI_AUTODISPATCH && success != NULL;
    if (context == MCHK_CLASSMSGINTEREST)
        class_ok = cls != NULL && strcmp((const char *)cls, "CallInChild") == 0 && success != NULL;
    if (success != NULL) *success = TRUE;
    return FALSE;
}

/* ULONG JournalPlaybackHook(HAB, BOOL fSkip, PQMSG): the message to play
 * is written into a QMSG at the program's layout. */
static int play_asked, play_skips, play_qmsg_ok;
static ULONG EXPENTRY playback_hook(HAB h, BOOL skip, PQMSG q)
{
    (void)h;
    if (skip) { play_skips++; return 0; }
    play_asked++;
    play_qmsg_ok = q != NULL;
    memset(q, 0, sizeof(QMSG));
    if (play_skips > 0) { q->msg = WM_NULL; return 0; }
    q->msg = WM_CHAR;
    q->mp1 = MPFROMSH2CH(KC_CHAR, 1, 0);
    q->mp2 = MPFROM2SHORT('k', 0);
    return 0;
}

static void window_checks(void)
{
    SWP swp;
    HWND child;
    ULONG colour = 0x00FF00;
    MRESULT r;

    check("WinSetWindowPos(SWP_MAXIMIZE) asks the client: WM_MINMAXFRAME with its SWP",
          WinSetWindowPos(frame, NULLHANDLE, 0, 0, 0, 0, SWP_MAXIMIZE) && minmax_calls == 1 && minmax_ok
          && (minmax_fl & SWP_MAXIMIZE));
    veto_next = 1;
    WinSetWindowPos(frame, NULLHANDLE, 0, 0, 0, 0, SWP_RESTORE);
    check("... its TRUE keeps the frame as it is",
          minmax_calls == 2 && (WinQueryWindowULong(frame, QWL_STYLE) & WS_MAXIMIZED));
    WinSetWindowPos(frame, NULLHANDLE, 0, 0, 0, 0, SWP_RESTORE);
    memset(&swp, 0, sizeof swp);
    swp.hwnd = frame;
    swp.fl = SWP_MAXIMIZE;
    minmax_ok = 0;
    check("WinSetMultWindowPos asks it too, in a chain of calls",
          WinSetMultWindowPos(hab, &swp, 1) && minmax_calls == 4 && minmax_ok && (minmax_fl & SWP_MAXIMIZE));
    WinSetWindowPos(frame, NULLHANDLE, 0, 0, 0, 0, SWP_RESTORE);

    old_frame = WinSubclassWindow(frame, frame_sub);
    WinSetWindowPos(frame, NULLHANDLE, 0, 0, 420, 320, SWP_SIZE);
    check("a subclassed frame is asked WM_QUERYFRAMECTLCOUNT", old_frame != NULL && count_calls >= 1 && count_answer >= 2);
    check("... and WM_FORMATFRAME with its array of SWPs, the client's among them", format_calls >= 1 && format_ok);
    WinSubclassWindow(frame, old_frame);

    WinRegisterClass(hab, (PCSZ)"CallInChild", child_proc, 0, 0);
    child = WinCreateWindow(client, (PCSZ)"CallInChild", (PCSZ)"", 0, 0, 0, 10, 10, client, HWND_TOP, ID_CHILD, NULL, NULL);
    check("WinSetPresParam tells the window: WM_PRESPARAMCHANGED with the parameter's id",
          child != NULLHANDLE && WinSetPresParam(child, PP_FOREGROUNDCOLOR, sizeof colour, &colour) && pres_calls == 1
          && pres_id == PP_FOREGROUNDCOLOR);
    WinSetWindowPos(child, NULLHANDLE, 5, 6, 40, 30, SWP_SIZE | SWP_MOVE);
    WinQueryWindowPos(child, &swp);
    check("WM_ADJUSTWINDOWPOS: the procedure's SWP is the window's place", adjust_ok && swp.cx == 50 && swp.x == 5);
    check("WM_CALCVALIDRECTS: the old and the new rectangle and the SWP", valid_ok);
    check("WM_WINDOWPOSCHANGED: the new and the old SWP", changed_ok);
    check("... whose default handling sends WM_SIZE", sized_ok);
    r = WinSendDlgItemMsg(client, ID_CHILD, WM_USER + 40, WIDE_MP1, MPFROMLONG(0x4040));
    check("WinSendDlgItemMsg: MPARAMs of 64 bits in, the MRESULT whole back", dlg_item_ok && r == (MRESULT)0x1234567890ULL);
}

/* The check-filter hook: asked about each message a range leaves out or
   lets in, TRUE takes it. */
static int filter_calls, filter_ok;

static BOOL EXPENTRY filter_hook(HAB h, PQMSG pq, ULONG first, ULONG last, ULONG fl)
{
    (void)h;
    if (pq->msg != WM_NORMAL) return FALSE;     /* a WM_PAINT that waits */
    filter_calls++;
    filter_ok = pq->hwnd == client && (ULONG_PTR)pq->mp1 == (ULONG_PTR)0x123456789ULL
        && (ULONG_PTR)pq->mp2 == 7 && first == WM_AUTO + 0x100 && last == WM_AUTO + 0x101 && fl == PM_REMOVE;
    return TRUE;
}

/* The message-input hook gives one key; the flag's place is written too. */
static int input_calls, input_ok;

static BOOL EXPENTRY msginput_hook(HAB h, PQMSG pq, BOOL skip, PBOOL no_record)
{
    (void)h;
    if (skip) return FALSE;
    if (input_calls++) return FALSE;
    input_ok = pq != NULL && no_record != NULL && *no_record == FALSE;
    memset(pq, 0, sizeof *pq);
    pq->msg = WM_CHAR;
    pq->mp1 = MPFROMSH2CH(KC_CHAR, 1, 0);
    pq->mp2 = MPFROM2SHORT('z', 0);
    *no_record = TRUE;
    return TRUE;
}

/* The device-context hook: one made, one freed. */
static int dc_made, dc_freed;
static HDC dc_seen;
static HWND dc_window;

static BOOL EXPENTRY dc_hook(HAB h, HDC hdc, HWND hwnd, BOOL associate)
{
    (void)h;
    if (associate) { dc_made++; dc_seen = hdc; dc_window = hwnd; }
    else if (hdc == dc_seen && hwnd == dc_window) dc_freed++;
    return TRUE;
}

static void hook_checks(HMQ hmq)
{
    QMSG q;
    HWND dc_owner;
    HDC hdc;
    check("WinSetHook HK_HELP with a 64-bit procedure", WinSetHook(hab, hmq, HK_HELP, HOOK(help_hook), NULLHANDLE));
    WinSendMsg(frame, WM_HELP, 0, MPFROM2SHORT(CMDSRC_OTHER, FALSE));
    check("... called with its five arguments, the window's RECTL the fifth", help_calls == 1 && help_ok);
    WinReleaseHook(hab, hmq, HK_HELP, HOOK(help_hook), NULLHANDLE);

    /* The kinds Warpine calls for no program are refused, not stored to
       stay silent. */
    {
        static const LONG never[] = { HK_LOADER, HK_REGISTERUSERMSG, HK_PLIST_ENTRY, HK_PLIST_EXIT, HK_CALLHOOK,
                                      HK_LOCKUP, HK_FLUSHBUF };
        unsigned i, refused = 0;
        for (i = 0; i < sizeof never / sizeof never[0]; i++)
            if (!WinSetHook(hab, hmq, never[i], HOOK(help_hook), NULLHANDLE)
                && ERRORIDERROR(WinGetLastError(hab)) == PMERR_INVALID_PARAMETERS) refused++;
        check("the seven hook kinds Warpine calls for no program are refused by name", refused == 7);
    }

    WinSetHook(hab, hmq, HK_CHECKMSGFILTER, HOOK(filter_hook), NULLHANDLE);
    WinPostMsg(client, WM_NORMAL, (MPARAM)(ULONG_PTR)0x123456789ULL, (MPARAM)7);
    check("WinSetHook HK_CHECKMSGFILTER: its 64-bit QMSG, the range and PM_REMOVE",
          WinPeekMsg(hab, &q, client, WM_AUTO + 0x100, WM_AUTO + 0x101, PM_REMOVE) && filter_calls == 1 && filter_ok);
    check("... TRUE takes a message out of the range, its parameters whole",
          q.msg == WM_NORMAL && (ULONG_PTR)q.mp1 == (ULONG_PTR)0x123456789ULL);
    WinReleaseHook(hab, hmq, HK_CHECKMSGFILTER, HOOK(filter_hook), NULLHANDLE);

    check("WinSetHook HK_MSGCONTROL", WinSetHook(hab, hmq, HK_MSGCONTROL, HOOK(control_hook), NULLHANDLE));
    check("WinSetMsgInterest asks it: seven arguments, the seventh the place of its answer",
          WinSetMsgInterest(client, WM_AUTO, SMI_AUTODISPATCH) && control_calls == 1 && control_ok);
    check("WinSetClassMsgInterest gives it the class's name",
          WinSetClassMsgInterest(hab, (PCSZ)"CallInChild", WM_AUTO, SMI_NOINTEREST) && control_calls == 2 && class_ok);
    WinReleaseHook(hab, hmq, HK_MSGCONTROL, HOOK(control_hook), NULLHANDLE);

    WinPostMsg(client, WM_AUTO, 0, 0);
    WinPostMsg(client, WM_NORMAL, 0, 0);
    check("a message of SMI_AUTODISPATCH goes to the procedure, the loop gets the next",
          WinGetMsg(hab, &q, client, WM_AUTO, WM_NORMAL) && q.msg == WM_NORMAL && auto_calls == 1);
    WinSetMsgInterest(client, WM_AUTO, SMI_RESET);

    WinSetFocus(HWND_DESKTOP, client);
    check("WinSetHook HK_JOURNALPLAYBACK on the system queue",
          WinSetHook(hab, NULLHANDLE, HK_JOURNALPLAYBACK, HOOK(playback_hook), NULLHANDLE));
    if (WinGetMsg(hab, &q, client, WM_CHAR, WM_CHAR)) WinDispatchMsg(hab, &q);
    WinReleaseHook(hab, NULLHANDLE, HK_JOURNALPLAYBACK, HOOK(playback_hook), NULLHANDLE);
    check("... the message it wrote into its 64-bit QMSG is played to the focus window",
          play_asked >= 1 && play_qmsg_ok && q.msg == WM_CHAR && SHORT1FROMMP(q.mp2) == 'k' && typed == 1);

    WinSetHook(hab, hmq, HK_MSGINPUT, HOOK(msginput_hook), NULLHANDLE);
    check("WinSetHook HK_MSGINPUT: the key it writes into its 64-bit QMSG is input",
          WinGetMsg(hab, &q, client, WM_CHAR, WM_CHAR) && input_ok && q.msg == WM_CHAR && SHORT1FROMMP(q.mp2) == 'z');
    WinReleaseHook(hab, hmq, HK_MSGINPUT, HOOK(msginput_hook), NULLHANDLE);

    WinSetHook(hab, hmq, HK_WINDOWDC, HOOK(dc_hook), NULLHANDLE);
    dc_owner = WinCreateWindow(client, WC_STATIC, (PCSZ)"", 0, 0, 0, 10, 10, client, HWND_TOP, 77, NULL, NULL);
    hdc = WinOpenWindowDC(dc_owner);
    WinDestroyWindow(dc_owner);
    check("WinSetHook HK_WINDOWDC: a window's device context made and freed",
          hdc != NULLHANDLE && dc_made == 1 && dc_seen == hdc && dc_window == dc_owner && dc_freed == 1);
    WinReleaseHook(hab, hmq, HK_WINDOWDC, HOOK(dc_hook), NULLHANDLE);
}

static void dde_checks(void)
{
    CONVCONTEXT ctx;
    memset(&ctx, 0, sizeof ctx);
    ctx.cb = sizeof ctx;
    ctx.idCountry = 49;
    ctx.usCodepage = 850;
    check("DDEINIT is 24 bytes", sizeof(DDEINIT) == 24);
    check("WinDdeInitiate", WinDdeInitiate(client, (PCSZ)"Srv", (PCSZ)"Sys", &ctx));
    check("... WM_DDE_INITIATE with a 64-bit DDEINIT: both names and the conversation context", initiate_ok);
    check("... WinDdeRespond's WM_DDE_INITIATEACK with one too", ack_ok);
}

/* A notebook page's dialog from a template in memory (past 4 GB where the
   host gives the area), its one item of the program's class. */
static int page_calls, page_ok;
static HWND page_kid;

static MRESULT EXPENTRY page_kid_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_CREATE) {
        PCREATESTRUCT cs = (PCREATESTRUCT)PVOIDFROMMP(mp2);
        PUSHORT data = (PUSHORT)PVOIDFROMMP(mp1);
        page_calls++;
        page_kid = hwnd;
        page_ok = cs != NULL && data != NULL && cs->pCtlData == (PVOID)data && data[2] == 0x5A5A && cs->id == ID_BUTTON
                  && cs->pszText != NULL && strcmp((const char *)cs->pszText, "Kid") == 0
                  && cs->pszClass != NULL && strcmp((const char *)cs->pszClass, "PageKid") == 0
                  && cs->hwndParent == WinQueryWindow(hwnd, QW_PARENT);
        return 0;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

static MRESULT EXPENTRY page_dlg_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    return WinDefDlgProc(hwnd, msg, mp1, mp2);
}

static void page_item_checks(ULONG page)
{
    /* DLGTEMPLATE (14 bytes), two DLGTITEMs (30 each), then the parts. */
    static const USHORT head[37] = {
        98, 0, 0, 14, 1, 0xFFFF, 0xFFFF,
        0, 1, 0, 1, 0, 0xFFFF, 0, 0, 0, 0, 100, 60, 1, 0xFFFF, 0xFFFF,
        0, 0, 7, 74, 3, 82, 0, 0x8000, 4, 4, 60, 12, ID_BUTTON, 0xFFFF, 86
    };
    static const USHORT data[4] = { 8, 0, 0x5A5A, 0x1234 };
    BOOKPAGEINFO bpi;
    PVOID mem = NULL;
    PBYTE t;
    if (DosAllocMem(&mem, 4096, PAG_COMMIT | PAG_READ | PAG_WRITE | WRP_OBJ_AREA) != NO_ERROR)
        DosAllocMem(&mem, 4096, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_ANY);
    t = (PBYTE)mem;
    memcpy(t, head, sizeof head);
    memcpy(t + 74, "PageKid", 8);
    memcpy(t + 82, "Kid", 4);
    memcpy(t + 86, data, sizeof data);
    WinRegisterClass(hab, (PCSZ)"PageKid", page_kid_proc, 0, 0);
    memset(&bpi, 0, sizeof bpi);
    bpi.cb = sizeof bpi;
    bpi.fl = BFA_PAGEFROMDLGTEMPLATE;
    bpi.bLoadDlg = TRUE;
    bpi.pfnPageDlgProc = (PFN)(PVOID)page_dlg_proc;
    bpi.pdlgtPage = (PDLGTEMPLATE)t;
    WinSendMsg(book, BKM_SETPAGEINFO, MPFROMLONG(page), MPFROMP(&bpi));
    check("a notebook page's item gets WM_CREATE: its 64-bit CREATESTRUCT and control data",
          page_calls == 1 && page_ok && WinIsWindow(hab, page_kid)
          && WinQueryWindow(page_kid, QW_PARENT) == (HWND)LONGFROMMR(WinSendMsg(book, BKM_QUERYPAGEWINDOWHWND, MPFROMLONG(page), 0)));
    DosFreeMem(mem);
}

static void control_checks(void)
{
    ULONG first, second;
    book = WinCreateWindow(client, WC_NOTEBOOK, (PCSZ)"", WS_VISIBLE, 0, 0, 200, 100, client, HWND_TOP, ID_BOOK, NULL, NULL);
    first = LONGFROMMR(WinSendMsg(book, BKM_INSERTPAGE, 0, MPFROM2SHORT(BKA_MAJOR, BKA_LAST)));
    second = LONGFROMMR(WinSendMsg(book, BKM_INSERTPAGE, 0, MPFROM2SHORT(BKA_MAJOR, BKA_LAST)));
    select_calls = 0;
    WinSendMsg(book, BKM_TURNTOPAGE, MPFROMLONG(second), 0);
    check("a notebook's BKN_PAGESELECTED with its PAGESELECTNOTIFY",
          book != NULLHANDLE && first != 0 && second != 0 && select_calls == 1 && select_ok && page_new == second
          && page_cur == first);
    page_item_checks(second);
    {
        /* The page's data: a pointer into the reservation area where the
         * host gives one, else a value of 64 bits that is no address. */
        PVOID far = NULL;
        ULONG_PTR data = DosAllocMem(&far, 4096, PAG_COMMIT | PAG_READ | PAG_WRITE | WRP_OBJ_AREA) == NO_ERROR
                         ? (ULONG_PTR)far + 0x10 : 0x123456789ABCDEF0UL;
        WinSendMsg(book, BKM_SETPAGEDATA, MPFROMLONG(first), (MPARAM)data);
        WinSendMsg(book, BKM_DELETEPAGE, MPFROMLONG(first), MPFROMSHORT(BKA_SINGLE));
        check("a notebook's BKN_PAGEDELETED with its DELETENOTIFY: the page's data, whole",
              sizeof(DELETENOTIFY) == 20 && delete_calls == 1 && deleted_data == data && data > 0xFFFFFFFFUL);
        if (far != NULL) DosFreeMem(far);
    }
    button = WinCreateWindow(client, WC_BUTTON, (PCSZ)"", WS_VISIBLE | BS_USERBUTTON, 210, 0, 40, 20, client, HWND_TOP,
                             ID_BUTTON, NULL, NULL);
    /* The frame is painted from the message loop, and the button's owner
       asked then. */
    WinInvalidateRect(frame, NULL, TRUE);
    {
        QMSG q;
        int i;
        for (i = 0; i < 50 && paint_calls == 0; i++) {
            while (WinPeekMsg(hab, &q, NULLHANDLE, 0, 0, PM_REMOVE)) WinDispatchMsg(hab, &q);
            if (paint_calls == 0) DosSleep(20);
        }
    }
    check("a user button's BN_PAINT with its USERBUTTON", button != NULLHANDLE && paint_calls >= 1 && paint_ok);
    WinDestroyWindow(book);
    WinDestroyWindow(button);
}

int main(void)
{
    HMQ hmq;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINMAX;
    hab = WinInitialize(0);
    hmq = WinCreateMsgQueue(hab, 0);
    WinRegisterClass(hab, (PCSZ)"CallIn", client_proc, CS_SIZEREDRAW, 0);
    frame = WinCreateStdWindow(HWND_DESKTOP, WS_VISIBLE, &flags, (PCSZ)"CallIn", (PCSZ)"Calls in", 0, NULLHANDLE, 0, &client);
    WinSetWindowPos(frame, HWND_TOP, 40, 40, 400, 300, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE);
    check("a frame and its client", frame != NULLHANDLE && client != NULLHANDLE);
    window_checks();
    hook_checks(hmq);
    dde_checks();
    control_checks();
    WinDestroyWindow(frame);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    {
        char line[48] = "we_callin_test: done ";
        char *p = line + strlen(line);
        *p++ = (char)('0' + passed / 10); *p++ = (char)('0' + passed % 10); *p++ = '/';
        *p++ = (char)('0' + total / 10); *p++ = (char)('0' + total % 10); *p++ = '\n'; *p = 0;
        say(line);
    }
    return passed == total ? 0 : 1;
}
