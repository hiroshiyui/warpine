/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_pm_test - a WE PM program (ADR-0188): a frame and a client window
 * whose window procedure is 64-bit code, called back by Warpine with
 * System V arguments. WM_CREATE from WinCreateStdWindow, WinSendMsg with
 * its MPARAMs and MRESULT, a posted message, WM_PAINT drawing with GPI,
 * the message loop with the 64-bit QMSG, WM_DESTROY from
 * WinDestroyWindow. Then the structures that hold pointers at 64 bits
 * (round six W2): WinFileDlg with a 64-bit FILEDLG and dialog procedure
 * (which names a file and presses OK itself), WinFontDlg with a 64-bit
 * FONTDLG, WinCreateHelpInstance with a 64-bit HELPINIT. Hooks with
 * 64-bit procedures: code page, destroy-window, find-word (round eight
 * W2), and the input, message-filter, send-message and journal-record
 * hooks with their QMSG / SMHSTRUCT at 64 bits (round nine W3): a posted
 * message seen and changed, one swallowed, WinCallMsgFilter, a send's
 * MPARAMs whole, a posted WM_CHAR recorded. DRAGTRANSFER and OBJCLASS at
 * 64 bits (round nine W4): DrgAllocDragtransfer's records, one posted by
 * DrgPostTransferMsg, WinEnumObjectClasses' chain in OBJ_ANY memory.
 * Last, refused
 * calls (ADR-0188 addendum 7): a pointer Warpine cannot pass makes a PM
 * call fail as PM's do, 0 with PMERR_INVALID_PARAMETERS, and a DOS call
 * return ERROR_INVALID_PARAMETER. Each check prints
 * an ok / FAIL line through DosWrite, then "done N/M". */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#define INCL_WINSTDFILE
#define INCL_WINSTDFONT
#define INCL_WINHELP
#include <os2.h>
#include <string.h>

static int passed, total;
static int created, user_seen, posted_seen, painted, destroyed;
/* WM_CREATE's mp2 read as a 64-bit CREATESTRUCT (round thirteen W3). */
static int create_ok;

static void say(const char *s)
{
    ULONG n;
    DosWrite(1, (PVOID)s, strlen(s), &n);
}

static void check(const char *what, int ok)
{
    total++;
    if (ok) passed++;
    say("we_pm_test: ");
    say(what);
    say(ok ? ": ok\n" : ": FAIL\n");
}

static MRESULT EXPENTRY client_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    switch (msg) {
    case WM_CREATE: {
        PCREATESTRUCT cs = (PCREATESTRUCT)PVOIDFROMMP(mp2);
        created++;
        create_ok = cs != NULL && cs->id == FID_CLIENT && cs->hwndParent != NULLHANDLE
                    && cs->hwndOwner == cs->hwndParent && cs->pszClass != NULL
                    && strcmp(cs->pszClass, "WeClient") == 0 && cs->pCtlData == NULL;
        return 0;
    }
    case WM_USER + 1:
        user_seen = LONGFROMMP(mp1) == 0x1234 && LONGFROMMP(mp2) == 0x5678;
        WinPostMsg(hwnd, WM_USER + 2, MPFROMLONG(7), 0);
        return MRFROMLONG(0xABCD);
    case WM_USER + 2:
        posted_seen += LONGFROMMP(mp1) == 7;
        return 0;
    case WM_PAINT: {
        RECTL r;
        POINTL at = { 10, 10 };
        HPS hps = WinBeginPaint(hwnd, NULLHANDLE, &r);
        GpiCharStringAt(hps, &at, 11, "WE PM hello");
        WinEndPaint(hps);
        painted++;
        /* Drawn: the loop may end. */
        WinPostMsg(hwnd, WM_QUIT, 0, 0);
        return 0;
    }
    case WM_DESTROY:
        destroyed++;
        break;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

/* The file dialog's procedure: names the file and presses OK itself. */
static MRESULT EXPENTRY file_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_INITDLG) {
        WinSetDlgItemText(hwnd, DID_FILENAME_ED, "WEFILE.TXT");
        WinPostMsg(hwnd, WM_COMMAND, MPFROMSHORT(DID_OK), 0);
    }
    return WinDefFileDlgProc(hwnd, msg, mp1, mp2);
}

/* The font dialog's procedure: presses OK itself. */
static MRESULT EXPENTRY font_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_INITDLG) WinPostMsg(hwnd, WM_COMMAND, MPFROMSHORT(DID_OK), 0);
    return WinDefFontDlgProc(hwnd, msg, mp1, mp2);
}

/* The dialog's title as its procedure finds it (round twenty-nine). */
static char far_dlg_title[32];
static MRESULT EXPENTRY far_file_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_INITDLG) WinQueryWindowText(hwnd, sizeof far_dlg_title, far_dlg_title);
    return file_proc(hwnd, msg, mp1, mp2);
}

/* WinFileDlg, WinFontDlg and WinCreateHelpInstance with their 64-bit
 * structures (round six W2). */
static void structure_checks(HAB hab)
{
    FILEDLG fd;
    FONTDLG fn;
    HELPINIT hi;
    HFILE hf;
    ULONG action, n;
    HWND help;
    static char family[64];

    check("FILEDLG, FONTDLG and HELPINIT are 360, 188 and 60 bytes",
          sizeof(FILEDLG) == 360 && sizeof(FONTDLG) == 188 && sizeof(HELPINIT) == 60);
    if (DosOpen("C:\\WEFILE.TXT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL) == 0) {
        DosWrite(hf, "x", 1, &n);
        DosClose(hf);
    }
    memset(&fd, 0, sizeof fd);
    fd.cbSize = sizeof fd;
    fd.fl = FDS_OPEN_DIALOG | FDS_CENTER;
    fd.pszTitle = "Pick a file";
    fd.pfnDlgProc = file_proc;
    strcpy(fd.szFullFile, "C:\\*");
    check("WinFileDlg with a 64-bit FILEDLG", WinFileDlg(HWND_DESKTOP, HWND_DESKTOP, &fd) != NULLHANDLE);
    check("... OK at its 64-bit lReturn, the file in szFullFile",
          fd.lReturn == DID_OK && fd.ulFQFCount == 1 && strcmp(fd.szFullFile, "C:\\WEFILE.TXT") == 0);
    memset(&fn, 0, sizeof fn);
    fn.cbSize = sizeof fn;
    fn.fl = FNTS_CENTER;
    fn.pszFamilyname = family;
    fn.usFamilyBufLen = sizeof family;
    fn.fxPointSize = MAKEFIXED(10, 0);
    fn.pfnDlgProc = font_proc;
    check("WinFontDlg with a 64-bit FONTDLG", WinFontDlg(HWND_DESKTOP, HWND_DESKTOP, &fn) != NULLHANDLE);
    check("... OK, the family written through its 8-byte pointer",
          fn.lReturn == DID_OK && family[0] != 0 && fn.fxPointSize != 0);
    memset(&hi, 0, sizeof hi);
    hi.cb = sizeof hi;
    hi.pszHelpWindowTitle = "WE help";
    hi.pszHelpLibraryName = "WEHELP.HLP";
    help = WinCreateHelpInstance(hab, &hi);
    check("WinCreateHelpInstance with a 64-bit HELPINIT", help != NULLHANDLE && hi.ulReturnCode == 0);
    if (help) WinDestroyHelpInstance(help);
}

/* The pointer structures WE calls convert since round eight W1: a
 * DEVOPENSTRUC's fields (DevOpenDC, SplQmOpen) as many as the count names,
 * and GpiPolygons' POLYGONs. */
static void struct_w1_checks(HAB hab)
{
    DEVOPENSTRUC dop;
    SIZEL sizl = { 0, 0 };
    BITMAPINFOHEADER2 bmi;
    POINTL pts[3] = { { 2, 2 }, { 17, 2 }, { 2, 17 } };
    POLYGON poly;
    POINTL at = { 4, 4 };
    HDC hdc, mem;
    HSPL hspl;
    HPS hps;
    HBITMAP hbm;

    memset(&dop, 0, sizeof dop);
    dop.pszLogAddress = "LPT9Q";
    dop.pszDriverName = "PDF";
    check("DevOpenDC reads a 64-bit DEVOPENSTRUC: another queue is not found",
          DevOpenDC(hab, OD_QUEUED, "*", 2, (PDEVOPENDATA)&dop, NULLHANDLE) == DEV_ERROR
          && ERRORIDERROR(WinGetLastError(hab)) == PMERR_SPL_QUEUE_NOT_FOUND);
    dop.pszLogAddress = "PDF";
    hdc = DevOpenDC(hab, OD_QUEUED, "*", 2, (PDEVOPENDATA)&dop, NULLHANDLE);
    check("... and the PDF printer's queue opens", hdc != DEV_ERROR && DevCloseDC(hdc) == DEV_OK);
    hdc = DevOpenDC(hab, OD_QUEUED, "*", 12, (PDEVOPENDATA)&dop, NULLHANDLE);
    check("... a count past DEVOPENSTRUC's 9 fields reads no further", hdc != DEV_ERROR && DevCloseDC(hdc) == DEV_OK);
    hspl = SplQmOpen("*", 2, (PQMOPENDATA)&dop);
    check("SplQmOpen reads a 64-bit DEVOPENSTRUC", hspl != NULLHANDLE && SplQmClose(hspl));
    mem = DevOpenDC(hab, OD_MEMORY, "*", 0, NULL, NULLHANDLE);
    hps = GpiCreatePS(hab, mem, &sizl, PU_PELS | GPIT_MICRO | GPIA_ASSOC);
    memset(&bmi, 0, sizeof bmi);
    bmi.cbFix = sizeof bmi;
    bmi.cx = 20; bmi.cy = 20; bmi.cPlanes = 1; bmi.cBitCount = 24;
    hbm = GpiCreateBitmap(hps, &bmi, 0, NULL, NULL);
    GpiSetBitmap(hps, hbm);
    GpiSetColor(hps, CLR_WHITE);
    GpiMove(hps, &pts[0]);
    poly.ulPoints = 2;
    poly.aPointl = &pts[1];
    GpiSetColor(hps, CLR_RED);
    check("GpiPolygons with a 64-bit POLYGON", GpiPolygons(hps, 1, &poly, POLYGON_BOUNDARY, 0) == GPI_OK);
    check("... fills the triangle", GpiQueryPel(hps, &at) == CLR_RED);
    GpiSetBitmap(hps, NULLHANDLE);
    GpiDeleteBitmap(hbm);
    GpiDestroyPS(hps);
    DevCloseDC(mem);
}

/* Hooks of a WE program (round eight W2): called System V as its window
 * procedures are; those given a 32-bit QMSG are refused. */
/* A hook procedure as WinSetHook's PFN (through void (*)(void), which
 * casts to any function type without a warning). */
#define HOOK(f) ((PFN)(void (*)(void))(f))

static ULONG cp_seen_old, cp_seen_new;
static HWND destroy_seen;

/* VOID CodePageChangedHook(HMQ, USHORT usOld, USHORT usNew) (the PM
 * Reference). */
static VOID EXPENTRY cp_hook(HMQ hmq, USHORT old_cp, USHORT new_cp)
{
    (void)hmq;
    cp_seen_old = old_cp;
    cp_seen_new = new_cp;
}

static BOOL EXPENTRY destroy_hook(HAB hab, HWND hwnd, ULONG reserved)
{
    (void)hab; (void)reserved;
    destroy_seen = hwnd;
    return FALSE;
}

static PSZ word_text, word_seen;
static int word_calls;

/* BOOL FindWordHook(USHORT usCodepage, PSZ pszText, ULONG cb, ULONG ich,
 * PULONG pichStart, PULONG pichEnd, PULONG pichNext) (the PM Reference):
 * the program's text, whole above 4 GB. FALSE: the default break. */
static BOOL EXPENTRY word_hook(USHORT cp, PSZ text, ULONG cb, ULONG ich, PULONG start, PULONG end, PULONG next)
{
    (void)cp; (void)cb; (void)ich; (void)start; (void)end; (void)next;
    word_calls++;
    word_seen = text;
    return FALSE;
}

/* Round nine W3: the hooks given a QMSG or SMHSTRUCT, at 64 bits. */
#define WIDE_MP1 ((MPARAM)(ULONG_PTR)0x0000000123456789ULL)
#define WIDE_MP2 ((MPARAM)(ULONG_PTR)0xFEDCBA9800000042ULL)
#define FILTER_CODE 0x4321

static HWND hook_win;
static int in_seen_ok, swallowed, filter_ok, send_ok, record_ok;
static MPARAM win_mp1;
static ULONG win_mp2;

static MRESULT EXPENTRY hook_client_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_USER + 10) {
        win_mp1 = mp1;
        win_mp2 = LONGFROMMP(mp2);
        return 0;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

/* BOOL InputHook(HAB, PQMSG, ULONG fs) (the PM Reference): it may change
 * the message; TRUE swallows it. */
static BOOL EXPENTRY input_hook(HAB hab, PQMSG q, ULONG fs)
{
    (void)hab; (void)fs;
    if (q->msg == WM_USER + 10) {
        in_seen_ok = q->hwnd == hook_win && q->mp1 == WIDE_MP1 && LONGFROMMP(q->mp2) == 0x42;
        q->mp2 = MPFROMLONG(0x99);
        return FALSE;
    }
    if (q->msg == WM_USER + 11) {
        swallowed++;
        return TRUE;
    }
    return FALSE;
}

/* BOOL MsgFilterHook(HAB, PQMSG, ULONG msgf). */
static BOOL EXPENTRY filter_hook(HAB hab, PQMSG q, ULONG msgf)
{
    (void)hab;
    filter_ok = q->hwnd == hook_win && q->msg == WM_USER + 12 && q->mp1 == WIDE_MP1 && msgf == FILTER_CODE;
    return msgf == FILTER_CODE;
}

/* VOID SendMsgHook(HAB, PSMHSTRUCT, BOOL fInterTask). */
static VOID EXPENTRY send_hook(HAB hab, PSMHSTRUCT s, BOOL inter)
{
    (void)hab;
    if (s->msg == WM_USER + 13)
        send_ok = s->hwnd == hook_win && s->mp1 == WIDE_MP1 && s->mp2 == WIDE_MP2 && s->model == PM_MODEL_2X && !inter;
}

/* VOID JournalRecordHook(HAB, PQMSG). */
static VOID EXPENTRY record_hook(HAB hab, PQMSG q)
{
    (void)hab;
    if (q->msg == WM_CHAR) record_ok = q->hwnd == hook_win && SHORT1FROMMP(q->mp2) == 'w';
}

static void qmsg_hook_checks(HAB hab, HMQ hmq)
{
    QMSG q;
    BOOL got;
    WinRegisterClass(hab, "WeHook", hook_client_proc, 0, 0);
    hook_win = WinCreateWindow(HWND_DESKTOP, "WeHook", "", 0, 0, 0, 10, 10, NULLHANDLE, HWND_TOP, 3, NULL, NULL);
    check("WinSetHook HK_INPUT with a 64-bit procedure", WinSetHook(hab, hmq, HK_INPUT, HOOK(input_hook), NULLHANDLE));
    WinPostMsg(hook_win, WM_USER + 11, 0, 0);
    WinPostMsg(hook_win, WM_USER + 10, WIDE_MP1, MPFROMLONG(0x42));
    got = WinGetMsg(hab, &q, hook_win, WM_USER + 10, WM_USER + 11);
    check("... a TRUE from it swallows the message before", got && q.msg == WM_USER + 10 && swallowed == 1);
    check("... it sees the posted message in its 64-bit QMSG, mp1 whole", in_seen_ok);
    WinDispatchMsg(hab, &q);
    check("... its change reaches WinGetMsg's QMSG and the window, mp1 still whole",
          q.mp1 == WIDE_MP1 && LONGFROMMP(q.mp2) == 0x99 && win_mp1 == WIDE_MP1 && win_mp2 == 0x99);
    WinReleaseHook(hab, hmq, HK_INPUT, HOOK(input_hook), NULLHANDLE);
    check("WinSetHook HK_MSGFILTER", WinSetHook(hab, hmq, HK_MSGFILTER, HOOK(filter_hook), NULLHANDLE));
    memset(&q, 0, sizeof q);
    q.hwnd = hook_win;
    q.msg = WM_USER + 12;
    q.mp1 = WIDE_MP1;
    check("... WinCallMsgFilter calls it with the 64-bit QMSG and msgf, and its TRUE comes back",
          WinCallMsgFilter(hab, &q, FILTER_CODE) && filter_ok);
    WinReleaseHook(hab, hmq, HK_MSGFILTER, HOOK(filter_hook), NULLHANDLE);
    check("WinSetHook HK_SENDMSG", WinSetHook(hab, hmq, HK_SENDMSG, HOOK(send_hook), NULLHANDLE));
    WinSendMsg(hook_win, WM_USER + 13, WIDE_MP1, WIDE_MP2);
    check("... it gets a 64-bit SMHSTRUCT, both MPARAMs whole", send_ok);
    WinReleaseHook(hab, hmq, HK_SENDMSG, HOOK(send_hook), NULLHANDLE);
    check("WinSetHook HK_JOURNALRECORD", WinSetHook(hab, hmq, HK_JOURNALRECORD, HOOK(record_hook), NULLHANDLE));
    WinPostMsg(hook_win, WM_CHAR, MPFROMSH2CH(KC_CHAR, 1, 0), MPFROM2SHORT('w', 0));
    if (WinGetMsg(hab, &q, hook_win, WM_CHAR, WM_CHAR)) WinDispatchMsg(hab, &q);
    check("... it sees the input message in its 64-bit QMSG", record_ok);
    WinReleaseHook(hab, hmq, HK_JOURNALRECORD, HOOK(record_hook), NULLHANDLE);
    WinDestroyWindow(hook_win);
}

static void hook_checks(HAB hab, HMQ hmq)
{
    HWND w;
    check("WinSetHook HK_CODEPAGECHANGED with a 64-bit procedure",
          WinSetHook(hab, hmq, HK_CODEPAGECHANGED, HOOK(cp_hook), NULLHANDLE));
    WinSetCp(hmq, 850);
    check("... called with the old and new code pages", cp_seen_new == 850 && cp_seen_old != 0);
    WinReleaseHook(hab, hmq, HK_CODEPAGECHANGED, HOOK(cp_hook), NULLHANDLE);
    check("WinSetHook HK_DESTROYWINDOW", WinSetHook(hab, hmq, HK_DESTROYWINDOW, HOOK(destroy_hook), NULLHANDLE));
    w = WinCreateWindow(HWND_DESKTOP, WC_STATIC, "x", 0, 0, 0, 10, 10, NULLHANDLE, HWND_TOP, 1, NULL, NULL);
    WinDestroyWindow(w);
    check("... called with the window destroyed", w != NULLHANDLE && destroy_seen == w);
    WinReleaseHook(hab, hmq, HK_DESTROYWINDOW, HOOK(destroy_hook), NULLHANDLE);
    {
        PVOID mem = NULL;
        HPS hps;
        RECTL rc = { 0, 0, 0, 40 };
        w = WinCreateWindow(HWND_DESKTOP, WC_STATIC, "", 0, 0, 0, 10, 40, NULLHANDLE, HWND_TOP, 2, NULL, NULL);
        if (DosAllocMem(&mem, 4096, PAG_READ | PAG_WRITE | PAG_COMMIT | OBJ_ANY) == 0) {
            word_text = (PSZ)mem;
            strcpy((char *)word_text, "aaaa bbbb cccc");
        }
        hps = WinGetPS(w);
        WinSetHook(hab, hmq, HK_FINDWORD, HOOK(word_hook), NULLHANDLE);
        WinDrawText(hps, 14, word_text, &rc, 0, 0, DT_WORDBREAK);
        check("HK_FINDWORD gets the program's text above 4 GB whole",
              (ULONG_PTR)word_text > 0xFFFFFFFFUL && word_calls > 0 && word_seen == word_text);
        WinReleaseHook(hab, hmq, HK_FINDWORD, HOOK(word_hook), NULLHANDLE);
        WinReleasePS(hps);
        WinDestroyWindow(w);
        if (mem) DosFreeMem(mem);
    }
    qmsg_hook_checks(hab, hmq);
}

/* Round nine W4: the drag-transfer records and the class chain at the
 * program's width. */
static void transfer_checks(HAB hab)
{
    PDRAGTRANSFER t = DrgAllocDragtransfer(2);
    HWND w = WinCreateWindow(HWND_DESKTOP, "WeHook", "", 0, 0, 0, 10, 10, NULLHANDLE, HWND_TOP, 4, NULL, NULL);
    POBJCLASS classes = NULL, c;
    ULONG size = 0, n = 0;
    int inside = 1;
    QMSG q;
    check("DrgAllocDragtransfer makes 64-bit DRAGTRANSFERs",
          t != NULL && sizeof(DRAGTRANSFER) == 32 && t[0].cb == sizeof(DRAGTRANSFER) && t[1].cb == sizeof(DRAGTRANSFER));
    if (t) {
        t[1].fsReply = 7;
        DrgPostTransferMsg(w, DM_RENDER, &t[1], 5, 0, FALSE);
        check("... DrgPostTransferMsg posts DM_RENDER with it, its fsReply cleared",
              WinGetMsg(hab, &q, w, DM_RENDER, DM_RENDER) && q.mp1 == (MPARAM)&t[1] && LONGFROMMP(q.mp2) == 5
              && t[1].fsReply == 0);
        check("... and DrgFreeDragtransfer frees it", DrgFreeDragtransfer(t));
    }
    WinDestroyWindow(w);
    WinEnumObjectClasses(NULL, &size);
    if (size == 0 || DosAllocMem((PPVOID)&classes, size, PAG_READ | PAG_WRITE | PAG_COMMIT | OBJ_ANY) != 0) classes = NULL;
    if (classes && WinEnumObjectClasses(classes, &size)) {
        for (c = classes; c != NULL && n < 1000; c = c->pNext, n++) {
            if ((char *)c < (char *)classes || (char *)c->pszClassName < (char *)classes
                || (char *)c->pszModName >= (char *)classes + size) inside = 0;
        }
    } else {
        n = 0;
    }
    check("WinEnumObjectClasses writes a chain of 64-bit OBJCLASS above 4 GB",
          classes != NULL && (ULONG_PTR)classes > 0xFFFFFFFFUL && n >= 14 && inside
          && strcmp(classes->pszClassName, "WPObject") == 0);
    if (classes) DosFreeMem(classes);
}

/* Strings past 4 GB (ADR-0210 stage 6, the PM modules' strings): memory
 * asked for with WRP_OBJ_AREA lies in the reservation area (ADR-0213
 * addendum), and PM calls take their strings from there. The
 * class's procedure makes such a call itself from WM_CREATE, inside
 * WinCreateWindow's. */
/* A window keeping its own text, and a subclassed entry field, sent their
 * window parameters as a 64-bit WNDPARAMS (round thirteen W3). */
static char  own_got[16];
static ULONG own_got_cch;
static int   own_set, own_query, field_set;
static PFNWP old_field;

static MRESULT EXPENTRY own_text_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    PWNDPARAMS wp = (PWNDPARAMS)PVOIDFROMMP(mp1);
    if (msg == WM_SETWINDOWPARAMS) {
        ULONG n = wp->cchText < sizeof(own_got) - 1 ? wp->cchText : sizeof(own_got) - 1;
        own_set++;
        own_got_cch = wp->cchText;
        memcpy(own_got, wp->pszText, n);
        own_got[n] = 0;
        return (MRESULT)FALSE;
    }
    if (msg == WM_QUERYWINDOWPARAMS) {
        own_query++;
        if (wp->fsStatus & WPM_TEXT) {
            ULONG n = wp->cchText > 6 ? 6 : wp->cchText;
            memcpy(wp->pszText, "secret", n);
            wp->cchText = n;
        } else if (wp->fsStatus & WPM_CCHTEXT) {
            wp->cchText = 6;
        }
        return (MRESULT)TRUE;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

static MRESULT EXPENTRY field_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_SETWINDOWPARAMS) field_set++;
    return old_field(hwnd, msg, mp1, mp2);
}

static void params_checks(HAB hab)
{
    HWND own, field;
    WNDPARAMS wp;
    char buf[16];
    check("WNDPARAMS and CREATESTRUCT are 40 and 68 bytes", sizeof(WNDPARAMS) == 40 && sizeof(CREATESTRUCT) == 68);
    WinRegisterClass(hab, "WeOwnText", own_text_proc, 0, 0);
    own = WinCreateWindow(HWND_DESKTOP, "WeOwnText", "", 0, 0, 0, 10, 10, NULLHANDLE, HWND_TOP, 1, NULL, NULL);
    check("WinSetWindowText sends a 64-bit WNDPARAMS, refused by the procedure",
          own != NULLHANDLE && !WinSetWindowText(own, "new") && own_set == 1 && own_got_cch == 3 && strcmp(own_got, "new") == 0);
    check("WinQueryWindowText gives the procedure's text",
          WinQueryWindowText(own, sizeof(buf), buf) == 6 && strcmp(buf, "secret") == 0 && own_query == 1);
    check("WinQueryWindowTextLength its length", WinQueryWindowTextLength(own) == 6 && own_query == 2);
    field = WinCreateWindow(HWND_DESKTOP, WC_ENTRYFIELD, "", 0, 0, 0, 100, 20, NULLHANDLE, HWND_TOP, 2, NULL, NULL);
    old_field = WinSubclassWindow(field, field_proc);
    check("a subclassed entry field passes WM_SETWINDOWPARAMS on to the built-in one",
          WinSetWindowText(field, "Hello") && field_set == 1 && WinQueryWindowText(field, sizeof(buf), buf) == 5
          && strcmp(buf, "Hello") == 0);
    memset(&wp, 0, sizeof(wp));
    wp.fsStatus = WPM_CCHTEXT | WPM_CBCTLDATA;
    wp.cbCtlData = 99;
    check("a built-in field answers a 64-bit WM_QUERYWINDOWPARAMS",
          (LONG)(LONG_PTR)WinSendMsg(field, WM_QUERYWINDOWPARAMS, MPFROMP(&wp), 0) == TRUE
          && wp.cchText == 5 && wp.cbCtlData == 0 && wp.fsStatus == 0);
    WinDestroyWindow(field);
    WinDestroyWindow(own);
}

static char *far_atom_name;
static ATOM far_atom;
static PRECTL far_inner_rect;
static BOOL far_inner_ok;
static int far_dispatched;
/* The text of window 77, which its procedure keeps: a window of the
 * program's class keeps none of its own (ADR-0209), given at its
 * creation in the CREATESTRUCT (round thirteen W3). */
/* A subclass that passes every message on to the built-in procedure
 * (ADR-0213 stage 5b: its message parameters may point past 4 GB). */
static PFNWP passed_on_to;
static MRESULT EXPENTRY pass_on(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    return passed_on_to(hwnd, msg, mp1, mp2);
}

static char far_text[32];
/* Window 80's control data and presentation parameters, as its WM_CREATE
 * has them (round twenty-nine). */
static PVOID far_create_mp1, far_create_ctl, far_create_pres;

static MRESULT EXPENTRY far_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    PWNDPARAMS wp = (PWNDPARAMS)PVOIDFROMMP(mp1);
    if (msg == WM_CREATE) {
        PCREATESTRUCT cs = (PCREATESTRUCT)PVOIDFROMMP(mp2);
        if (cs && cs->id == 80) {
            far_create_mp1 = PVOIDFROMMP(mp1);
            far_create_ctl = cs->pCtlData;
            far_create_pres = cs->pPresParams;
        }
        if (cs && cs->id == 77 && cs->pszText) {
            strncpy(far_text, cs->pszText, sizeof(far_text) - 1);
        }
    }
    if (WinQueryWindowUShort(hwnd, QWS_ID) == 77) {
        if (msg == WM_SETWINDOWPARAMS && (wp->fsStatus & WPM_TEXT)) {
            ULONG n = wp->cchText < sizeof(far_text) - 1 ? wp->cchText : sizeof(far_text) - 1;
            memcpy(far_text, wp->pszText, n);
            far_text[n] = 0;
            return (MRESULT)TRUE;
        }
        if (msg == WM_QUERYWINDOWPARAMS && (wp->fsStatus & WPM_TEXT)) {
            ULONG n = strlen(far_text);
            if (n > wp->cchText) n = wp->cchText;
            memcpy(wp->pszText, far_text, n);
            wp->cchText = n;
            return (MRESULT)TRUE;
        }
    }
    if (msg == WM_USER + 28 && mp1 == (MPARAM)0x123456789AUL && mp2 == (MPARAM)3) far_dispatched++;
    if (msg == WM_CREATE && far_atom_name) {
        far_atom = WinAddAtom(WinQuerySystemAtomTable(), far_atom_name);
        /* A record written past 4 GB by a call made inside another. */
        if (far_inner_rect) far_inner_ok = WinQueryWindowRect(hwnd, far_inner_rect);
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

/* The structures three built-in controls take in messages, at this
 * program's width (round thirty-four): each with all its memory in the
 * 0x1000 bytes at `m`, which the caller has below 4 GB or in the
 * reservation area. */

/* A notebook page's BOOKPAGEINFO (108 bytes here: its pointers 8, and its
 * page data pointer-sized, ADR-0214): set, then asked back into buffers
 * the structure names. The page's data is a pointer into `m`, whole both
 * ways, by the structure and by BKM_SETPAGEDATA / BKM_QUERYPAGEDATA; so is
 * a value of 64 bits that is no address. */
static int notebook_ok(char *m)
{
    HWND book = WinCreateWindow(HWND_DESKTOP, WC_NOTEBOOK, "", 0, 0, 0, 300, 200, NULLHANDLE, HWND_TOP, 41, NULL, NULL);
    ULONG page = LONGFROMMR(WinSendMsg(book, BKM_INSERTPAGE, 0, MPFROM2SHORT(BKA_MAJOR | BKA_STATUSTEXTON, BKA_LAST)));
    PBOOKPAGEINFO info = (PBOOKPAGEINFO)m;
    char *status = m + 0x200, *tab = m + 0x240, *out_status = m + 0x300, *out_tab = m + 0x340;
    int ok;

    strcpy(status, "Status here");
    strcpy(tab, "A tab");
    memset(info, 0, sizeof *info);
    info->cb = sizeof *info;
    info->fl = BFA_PAGEDATA | BFA_STATUSLINE | BFA_MAJORTABTEXT;
    info->ulPageData = (ULONG_PTR)(m + 0x400);
    info->pszStatusLine = status;
    info->pszMajorTab = tab;
    ok = book != NULLHANDLE && page != 0 && sizeof *info == 108 && sizeof(DELETENOTIFY) == 20
         && LONGFROMMR(WinSendMsg(book, BKM_SETPAGEINFO, MPFROMLONG(page), MPFROMP(info)));
    memset(info, 0, sizeof *info);
    memset(out_status, 0x7E, 16);
    info->cb = sizeof *info;
    info->fl = BFA_PAGEDATA | BFA_STATUSLINE | BFA_MAJORTABTEXT;
    info->cbStatusLine = 7;
    info->pszStatusLine = out_status;
    info->cbMajorTab = 32;
    info->pszMajorTab = out_tab;
    ok = ok && LONGFROMMR(WinSendMsg(book, BKM_QUERYPAGEINFO, MPFROMLONG(page), MPFROMP(info)))
         && info->ulPageData == (ULONG_PTR)(m + 0x400) && strcmp(out_status, "Status") == 0 && out_status[7] == 0x7E
         && strcmp(out_tab, "A tab") == 0 && info->pszStatusLine == out_status
         && (ULONG_PTR)WinSendMsg(book, BKM_QUERYPAGEDATA, MPFROMLONG(page), 0) == (ULONG_PTR)(m + 0x400)
         && WinSendMsg(book, BKM_SETPAGEDATA, MPFROMLONG(page), MPFROMP(m + 0x408))
         && (ULONG_PTR)WinSendMsg(book, BKM_QUERYPAGEDATA, MPFROMLONG(page), 0) == (ULONG_PTR)(m + 0x408)
         && WinSendMsg(book, BKM_SETPAGEDATA, MPFROMLONG(page), (MPARAM)0xFEDCBA9876543210UL)
         && (ULONG_PTR)WinSendMsg(book, BKM_QUERYPAGEDATA, MPFROMLONG(page), 0) == 0xFEDCBA9876543210UL;
    /* The tab's text by its own message, from the same place. */
    strcpy(tab, "Second");
    ok = ok && LONGFROMMR(WinSendMsg(book, BKM_SETTABTEXT, MPFROMLONG(page), MPFROMP(tab)));
    {
        PBOOKTEXT bt = (PBOOKTEXT)(m + 0x400);
        bt->pString = out_tab;
        bt->textLen = 32;
        ok = ok && LONGFROMMR(WinSendMsg(book, BKM_QUERYTABTEXT, MPFROMLONG(page), MPFROMP(bt))) == 6
             && strcmp(out_tab, "Second") == 0;
    }
    WinDestroyWindow(book);
    return ok;
}

/* A spin button's array: pointers of 8 bytes. */
static int spin_ok(char *m)
{
    HWND spin = WinCreateWindow(HWND_DESKTOP, WC_SPINBUTTON, "", SPBS_MASTER | SPBS_READONLY, 0, 0, 100, 24,
                                NULLHANDLE, HWND_TOP, 42, NULL, NULL);
    PSZ *array = (PSZ *)m;
    char *out = m + 0x300;
    int ok;

    strcpy(m + 0x100, "Mon");
    strcpy(m + 0x110, "Tue");
    strcpy(m + 0x120, "Wed");
    array[0] = m + 0x100; array[1] = m + 0x110; array[2] = m + 0x120;
    ok = spin != NULLHANDLE && LONGFROMMR(WinSendMsg(spin, SPBM_SETARRAY, MPFROMP(array), MPFROMLONG(3)))
         && LONGFROMMR(WinSendMsg(spin, SPBM_SETCURRENTVALUE, MPFROMLONG(2), 0));
    out[0] = 0;
    ok = ok && LONGFROMMR(WinSendMsg(spin, SPBM_QUERYVALUE, MPFROMP(out), MPFROM2SHORT(16, SPBQ_DONOTUPDATE)))
         && strcmp(out, "Wed") == 0;
    WinDestroyWindow(spin);
    return ok;
}

/* An MLE's transfer buffer, the IPT and count of an import and an
 * export, and MLM_SEARCH's structure with its two strings. */
static int mle_ok(char *m)
{
    HWND mle = WinCreateWindow(HWND_DESKTOP, WC_MLE, "", 0, 0, 0, 300, 100, NULLHANDLE, HWND_TOP, 43, NULL, NULL);
    char *buf = m + 0x100, *text = m + 0x400;
    IPT *ipt = (IPT *)(m + 0x200);
    ULONG *count = (ULONG *)(m + 0x210), *size = (ULONG *)(m + 0x220);
    PVOID *where = (PVOID *)(m + 0x228);
    MLE_SEARCHDATA *find = (MLE_SEARCHDATA *)(m + 0x240);
    int ok;

    ok = mle != NULLHANDLE && LONGFROMMR(WinSendMsg(mle, MLM_SETIMPORTEXPORT, MPFROMP(buf), MPFROMLONG(64)));
    *where = NULL; *size = 0;
    ok = ok && LONGFROMMR(WinSendMsg(mle, MLM_QUERYIMPORTEXPORT, MPFROMP(where), MPFROMP(size)))
         && *where == (PVOID)buf && *size == 64;
    memcpy(buf, "a cat, a Cat", 12);
    *ipt = 0;
    ok = ok && LONGFROMMR(WinSendMsg(mle, MLM_IMPORT, MPFROMP(ipt), MPFROMLONG(12))) == 12 && *ipt == 12;
    memset(buf, 0x7E, 16);
    *ipt = 2; *count = 3;
    ok = ok && LONGFROMMR(WinSendMsg(mle, MLM_EXPORT, MPFROMP(ipt), MPFROMP(count))) == 3
         && memcmp(buf, "cat\x7E", 4) == 0 && *ipt == 5 && *count == 0;
    strcpy(m + 0x300, "cat");
    strcpy(m + 0x310, "dog");
    memset(find, 0, sizeof *find);
    find->cb = sizeof *find;
    find->pchFind = m + 0x300;
    find->pchReplace = m + 0x310;
    find->cchFind = -1;
    find->cchReplace = -1;
    find->iptStart = 3;
    find->iptStop = -1;
    ok = ok && LONGFROMMR(WinSendMsg(mle, MLM_SEARCH, MPFROMLONG(0), MPFROMP(find))) && find->iptStart == 9 && find->cchFound == 3;
    find->iptStart = 0;
    ok = ok && LONGFROMMR(WinSendMsg(mle, MLM_SEARCH, MPFROMLONG(MLFSEARCH_CHANGEALL), MPFROMP(find)))
         && WinQueryWindowText(mle, 64, text) == 12 && strcmp(text, "a dog, a dog") == 0;
    WinDestroyWindow(mle);
    return ok;
}

/* A slider's scale text asked into a buffer, a circular slider's SHORTs
 * and its CSBITMAPDATA. */
static int sliders_ok(char *m)
{
    HWND slider = WinCreateWindow(HWND_DESKTOP, WC_SLIDER, "", 0, 0, 0, 200, 40, NULLHANDLE, HWND_TOP, 44, NULL, NULL);
    HWND dial = WinCreateWindow(HWND_DESKTOP, WC_CIRCULARSLIDER, "", 0, 0, 0, 120, 120, NULLHANDLE, HWND_TOP, 45, NULL, NULL);
    PSHORT n = (PSHORT)m;
    PCSBITMAPDATA bits = (PCSBITMAPDATA)(m + 0x40);
    char *text = m + 0x100, *out = m + 0x140;
    int ok;

    strcpy(text, "Mid");
    memset(out, 0x7E, 8);
    ok = slider != NULLHANDLE && dial != NULLHANDLE
         && LONGFROMMR(WinSendMsg(slider, SLM_SETSCALETEXT, MPFROMLONG(0), MPFROMP(text)))
         && LONGFROMMR(WinSendMsg(slider, SLM_QUERYSCALETEXT, MPFROM2SHORT(0, 3), MPFROMP(out))) == 2
         && memcmp(out, "Mi\0\x7E", 4) == 0;
    n[0] = n[1] = n[2] = 0;
    ok = ok && LONGFROMMR(WinSendMsg(dial, CSM_SETRANGE, MPFROMLONG(10), MPFROMLONG(90)))
         && LONGFROMMR(WinSendMsg(dial, CSM_SETVALUE, MPFROMLONG(42), 0))
         && LONGFROMMR(WinSendMsg(dial, CSM_QUERYRANGE, MPFROMP(&n[0]), MPFROMP(&n[1])))
         && LONGFROMMR(WinSendMsg(dial, CSM_QUERYVALUE, MPFROMP(&n[2]), 0))
         && n[0] == 10 && n[1] == 90 && n[2] == 42;
    memset(bits, 0, sizeof *bits);
    ok = ok && LONGFROMMR(WinSendMsg(dial, CSM_SETBITMAPDATA, MPFROMP(bits), 0));
    WinDestroyWindow(slider);
    WinDestroyWindow(dial);
    return ok;
}

/* A broadcast to a frame's built-in children with a pointer: the spin
 * button among them takes its array from where the program has it. */
static int broadcast_ok(char *m)
{
    ULONG flags = FCF_TITLEBAR | FCF_SHELLPOSITION;
    HWND client = NULLHANDLE;
    HWND frame = WinCreateStdWindow(HWND_DESKTOP, 0, &flags, WC_STATIC, "before", 0, NULLHANDLE, 46, &client);
    HWND spin = WinCreateWindow(frame, WC_SPINBUTTON, "", SPBS_MASTER | SPBS_READONLY, 0, 0, 100, 24, NULLHANDLE, HWND_TOP, 47, NULL, NULL);
    PSZ *array = (PSZ *)m;
    char *out = m + 0x300;
    int ok;

    strcpy(m + 0x100, "North");
    strcpy(m + 0x110, "South");
    array[0] = m + 0x100; array[1] = m + 0x110;
    /* Sent to every child of the frame; only the spin button knows it. */
    ok = frame != NULLHANDLE && spin != NULLHANDLE
         && WinBroadcastMsg(frame, SPBM_SETARRAY, MPFROMP(array), MPFROMLONG(2), BMSG_SEND);
    out[0] = 0;
    ok = ok && LONGFROMMR(WinSendMsg(spin, SPBM_SETCURRENTVALUE, MPFROMLONG(1), 0))
         && LONGFROMMR(WinSendMsg(spin, SPBM_QUERYVALUE, MPFROMP(out), MPFROM2SHORT(16, SPBQ_DONOTUPDATE)))
         && strcmp(out, "South") == 0;
    WinDestroyWindow(frame);
    return ok;
}

static char low_block[0x1000];

static void control_structure_checks(void)
{
    check("a notebook page's BOOKPAGEINFO at this program's width, set and asked back", notebook_ok(low_block));
    check("a spin button's array of 8-byte pointers", spin_ok(low_block));
    check("an MLE's transfer buffer, IPT, count and MLE_SEARCHDATA", mle_ok(low_block));
    check("a slider's scale text, a circular slider's SHORTs and CSBITMAPDATA", sliders_ok(low_block));
    check("WinBroadcastMsg(BMSG_SEND) gives a built-in window its pointer", broadcast_ok(low_block));
}

static void far_string_checks(HAB hab)
{
    PVOID far = 0, bare = 0, low_bare = 0;
    char *f, text[32];
    HWND hwnd, frame, *client;
    ULONG *flags;
    PRECTL r;
    PSWP swp;

    /* 16 MB each, one committed and one only reserved. */
    if (DosAllocMem(&far, 0x1000000, PAG_COMMIT | PAG_READ | PAG_WRITE | WRP_OBJ_AREA) != NO_ERROR || (ULONG_PTR)far < 0x8000000000UL
        || DosAllocMem(&bare, 0x1000000, PAG_READ | PAG_WRITE | WRP_OBJ_AREA) != NO_ERROR || (ULONG_PTR)bare < 0x8000000000UL) {
        say("skipped: no memory past 4 GB\n");
        return;
    }
    f = far;
    strcpy(f, "WeFarClass");
    strcpy(f + 0xFFA, "a title past 4 GB");    /* across two pages */
    strcpy(f + 0x2000, "WeFarAtom");
    strcpy(f + 0x2100, "set from the area");
    far_atom_name = f + 0x2000;
    /* Records the calls write (ADR-0210 stage 6, PM calls' records). */
    flags = (ULONG *)(f + 0x3000);
    client = (HWND *)(f + 0x3008);
    far_inner_rect = (PRECTL)(f + 0x3010);
    swp = (PSWP)(f + 0x3100);
    r = (PRECTL)(f + 0x4FF8);                  /* across two pages */
    *flags = FCF_TITLEBAR | FCF_SHELLPOSITION;
    *client = NULLHANDLE;
    check("WinRegisterClass with its name past 4 GB", WinRegisterClass(hab, f, far_proc, 0, 0));
    hwnd = WinCreateWindow(HWND_DESKTOP, f, f + 0xFFA, 0, 0, 0, 10, 10, HWND_DESKTOP, HWND_TOP, 77, NULL, NULL);
    memset(text, 0, sizeof(text));
    check("WinCreateWindow with its class and text past 4 GB, the text in its CREATESTRUCT",
          hwnd != NULLHANDLE && WinQueryWindowText(hwnd, sizeof(text), text) == 17 && strcmp(text, "a title past 4 GB") == 0
          && strcmp(far_text, "a title past 4 GB") == 0);
    frame = WinCreateStdWindow(HWND_DESKTOP, 0, flags, f, f + 0xFFA, 0, NULLHANDLE, 78, client);
    memset(text, 0, sizeof(text));
    check("WinCreateStdWindow with them there",
          frame != NULLHANDLE && WinQueryWindowText(frame, sizeof(text), text) == 17
          && strcmp(text, "a title past 4 GB") == 0);
    check("... and its procedure's own call with a string there, inside it",
          far_atom != 0 && WinFindAtom(WinQuerySystemAtomTable(), "WeFarAtom") == far_atom);
    check("... its client's handle written past 4 GB after WM_CREATE ran",
          *client != NULLHANDLE && WinQueryWindow(*client, QW_PARENT) == frame);
    check("... and the record its procedure asked for from inside the call",
          far_inner_ok && far_inner_rect->xLeft == 0 && far_inner_rect->yBottom == 0);
    check("WinQueryWindowRect and WinQueryWindowPos write records past 4 GB",
          WinQueryWindowRect(hwnd, r) && r->xLeft == 0 && r->xRight == 10 && r->yTop == 10
          && WinQueryWindowPos(hwnd, swp) && swp->cx == 10 && swp->cy == 10 && swp->hwnd == hwnd);
    check("WinSetRect and WinInflateRect change one there",
          WinSetRect(hab, r, 1, 2, 3, 4) && WinInflateRect(hab, r, 1, 1)
          && r->xLeft == 0 && r->yBottom == 1 && r->xRight == 4 && r->yTop == 5);
    /* (Round twenty-three: its length is the call's own, it was refused.) */
    memset(f + 0x3200, 0x55, 32);
    check("WinQueryWindowText writes a buffer there, as long as the call says",
          WinQueryWindowText(hwnd, 16, f + 0x3200) == 15 && memcmp(f + 0x3200, "a title past 4 ", 16) == 0
          && f[0x3210] == 0x55);
    memset(text, 0, sizeof(text));
    check("WinSetWindowText from the area", WinSetWindowText(hwnd, f + 0x2100)
          && WinQueryWindowText(hwnd, sizeof(text), text) == 17 && strcmp(text, "set from the area") == 0);
    /* Round twenty-four: Warpine's own handling of a message takes such a
       pointer too, here behind a subclass that passes the message on. */
    {
        HWND label = WinCreateWindow(hwnd, WC_STATIC, "a label", SS_TEXT, 0, 0, 10, 10, hwnd, HWND_TOP, 79, NULL, NULL);
        passed_on_to = WinSubclassWindow(frame, pass_on);
        r->xLeft = r->yBottom = 0;
        r->xRight = 200;
        r->yTop = 100;
        check("WinCalcFrameRect through a subclass, its rectangle past 4 GB",
              passed_on_to != NULL && WinCalcFrameRect(frame, r, TRUE) && r->yTop - r->yBottom < 100);
        WinSubclassWindow(frame, passed_on_to);
        passed_on_to = WinSubclassWindow(label, pass_on);
        memset(f + 0x3300, 0x55, 16);
        check("WinQueryWindowText on a subclassed control, its buffer past 4 GB",
              label != NULLHANDLE && passed_on_to != NULL && WinQueryWindowText(label, 16, f + 0x3300) == 7
              && strcmp(f + 0x3300, "a label") == 0);
        WinSubclassWindow(label, passed_on_to);
        WinDestroyWindow(label);
    }
    /* PMGPI and the registry's PM modules (ADR-0213 stage 5c): their
       points, strings and buffers past 4 GB, by the lengths the calls say. */
    {
        HPS hps = WinGetPS(hwnd);
        PPOINTL p = (PPOINTL)(f + 0x3FFC), q = (PPOINTL)(f + 0x4100), box = (PPOINTL)(f + 0x4FE8);
        POINTL low_box[TXTBOX_COUNT];
        HSTR hstr;
        p->x = 7;                                  /* across two pages */
        p->y = 9;
        q->x = q->y = -1;
        check("GpiMove and GpiQueryCurrentPosition with their points past 4 GB",
              hps != NULLHANDLE && GpiMove(hps, p) && GpiQueryCurrentPosition(hps, q) && q->x == 7 && q->y == 9);
        strcpy(f + 0x4200, "a text box");
        memset(box, 0x55, TXTBOX_COUNT * sizeof(POINTL));
        check("GpiQueryTextBox with its string and its points past 4 GB",
              GpiQueryTextBox(hps, 10, f + 0x4200, TXTBOX_COUNT, box) && GpiQueryTextBox(hps, 10, "a text box", TXTBOX_COUNT, low_box)
              && box[TXTBOX_TOPRIGHT].x > 0 && memcmp(box, low_box, sizeof(low_box)) == 0);
        WinReleasePS(hps);
        strcpy(f + 0x5000, "WePmTest");
        strcpy(f + 0x5100, "NoSuchKey");
        strcpy(f + 0x5FFA, "the default");           /* across two pages */
        memset(f + 0x6FF8, 0x55, 32);
        check("PrfQueryProfileString with its names, default and buffer past 4 GB",
              PrfQueryProfileString(HINI_USERPROFILE, f + 0x5000, f + 0x5100, f + 0x5FFA, f + 0x6FF8, 32) == 12
              && strcmp(f + 0x6FF8, "the default") == 0);
        strcpy(f + 0x7000, "a drag string");
        hstr = DrgAddStrHandle(f + 0x7000);
        memset(f + 0x7FF8, 0x55, 32);
        check("DrgAddStrHandle and DrgQueryStrName with their strings past 4 GB",
              hstr != NULLHANDLE && DrgQueryStrName(hstr, 32, f + 0x7FF8) == 13 && strcmp(f + 0x7FF8, "a drag string") == 0);
        DrgDeleteStrHandle(hstr);
    }
    /* Round twenty-seven (ADR-0213 stage 6): a structure laid out
       otherwise in a WE program (a QMSG, a CLASSINFO) may itself lie in
       the area: it is read there and written back there. */
    {
        PQMSG q = (PQMSG)(f + 0x8FF0);         /* across two pages */
        PCLASSINFO ci = (PCLASSINFO)(f + 0xA000);
        HWND target = WinCreateWindow(HWND_DESKTOP, f, "", 0, 0, 0, 1, 1, HWND_DESKTOP, HWND_TOP, 79, NULL, NULL);
        MPARAM big = (MPARAM)0x123456789AUL;
        memset(q, 0x55, sizeof(*q));
        check("WinPeekMsg with its QMSG past 4 GB, its message parameters whole",
              target != NULLHANDLE && WinPostMsg(target, WM_USER + 27, big, (MPARAM)2)
              && WinPeekMsg(hab, q, target, WM_USER + 27, WM_USER + 27, PM_REMOVE)
              && q->hwnd == target && q->msg == WM_USER + 27 && q->mp1 == big && q->mp2 == (MPARAM)2);
        memset(ci, 0, sizeof(*ci));
        check("WinQueryClassInfo with its CLASSINFO past 4 GB",
              WinQueryClassInfo(hab, f, ci) && ci->pfnWindowProc == far_proc);
        /* WinDispatchMsg reads its QMSG there, the parameters whole. */
        memset(q, 0, sizeof(*q));
        q->hwnd = target;
        q->msg = WM_USER + 28;
        q->mp1 = big;
        q->mp2 = (MPARAM)3;
        far_dispatched = 0;
        WinDispatchMsg(hab, q);
        check("WinDispatchMsg with its QMSG past 4 GB, its message parameters whole", far_dispatched == 1);
        WinDestroyWindow(target);
    }
    /* ... and what such a structure's pointers name may lie there too
       (copies as long as the call reads or writes, we_exec.rs). */
    {
        PDEVOPENSTRUC dop = (PDEVOPENSTRUC)(f + 0xB000);
        PPRFPROFILE prf = (PPRFPROFILE)(f + 0xB100);
        PPOLYGON poly = (PPOLYGON)(f + 0xB200);
        PPOINTL pts = (PPOINTL)(f + 0xBFF4);   /* across two pages */
        PHELPINIT hi = (PHELPINIT)(f + 0xB300);
        SIZEL sizl = { 0, 0 };
        BITMAPINFOHEADER2 bmi;
        POINTL at = { 4, 4 };
        HDC hdc, mem;
        HPS hps;
        HBITMAP hbm;
        HWND help;

        memset(dop, 0, sizeof(*dop));
        strcpy(f + 0xC000, "LPT9Q");
        strcpy(f + 0xC100, "PDF");
        dop->pszLogAddress = f + 0xC000;
        dop->pszDriverName = f + 0xC100;
        check("DevOpenDC with its open data and its strings past 4 GB: another queue is not found",
              DevOpenDC(hab, OD_QUEUED, "*", 2, (PDEVOPENDATA)dop, NULLHANDLE) == DEV_ERROR
              && ERRORIDERROR(WinGetLastError(hab)) == PMERR_SPL_QUEUE_NOT_FOUND);
        check("SplQmOpen with them there: no queue",
              SplQmOpen("*", 2, (PQMOPENDATA)dop) == NULLHANDLE
              && ERRORIDERROR(WinGetLastError(hab)) == PMERR_SPL_QUEUE_NOT_FOUND);
        dop->pszLogAddress = f + 0xC100;
        hdc = DevOpenDC(hab, OD_QUEUED, "*", 2, (PDEVOPENDATA)dop, NULLHANDLE);
        check("... and the PDF printer's queue opens, named there", hdc != DEV_ERROR && DevCloseDC(hdc) == DEV_OK);

        memset(prf, 0, sizeof(*prf));
        prf->cchUserName = 64;
        prf->pszUserName = f + 0xCFE0;           /* across two pages */
        prf->cchSysName = 64;
        prf->pszSysName = f + 0xD100;
        memset(f + 0xCFE0, 0x55, 64);
        memset(f + 0xD100, 0x55, 64);
        check("PrfQueryProfile with its PRFPROFILE and its buffers past 4 GB",
              PrfQueryProfile(hab, prf) && prf->cchUserName == 64
              && strstr(f + 0xCFE0, ".INI") != NULL && strstr(f + 0xD100, ".INI") != NULL
              && prf->pszUserName == f + 0xCFE0);

        mem = DevOpenDC(hab, OD_MEMORY, "*", 0, NULL, NULLHANDLE);
        hps = GpiCreatePS(hab, mem, &sizl, PU_PELS | GPIT_MICRO | GPIA_ASSOC);
        memset(&bmi, 0, sizeof bmi);
        bmi.cbFix = sizeof bmi;
        bmi.cx = 20; bmi.cy = 20; bmi.cPlanes = 1; bmi.cBitCount = 24;
        hbm = GpiCreateBitmap(hps, &bmi, 0, NULL, NULL);
        GpiSetBitmap(hps, hbm);
        pts[0].x = 2; pts[0].y = 2; pts[1].x = 17; pts[1].y = 2; pts[2].x = 2; pts[2].y = 17;
        GpiMove(hps, &pts[0]);
        poly->ulPoints = 2;
        poly->aPointl = &pts[1];
        GpiSetColor(hps, CLR_RED);
        check("GpiPolygons with its POLYGON and its points past 4 GB fills the triangle",
              GpiPolygons(hps, 1, poly, POLYGON_BOUNDARY, 0) == GPI_OK && GpiQueryPel(hps, &at) == CLR_RED);
        GpiSetBitmap(hps, NULLHANDLE);
        GpiDeleteBitmap(hbm);
        GpiDestroyPS(hps);
        DevCloseDC(mem);

        memset(hi, 0, sizeof(*hi));
        hi->cb = sizeof(*hi);
        strcpy(f + 0xD200, "WE help from the area");
        strcpy(f + 0xD300, "WEHELP.HLP");
        hi->pszHelpWindowTitle = f + 0xD200;
        hi->pszHelpLibraryName = f + 0xD300;
        hi->ulReturnCode = 77;
        help = WinCreateHelpInstance(hab, hi);
        check("WinCreateHelpInstance with its HELPINIT and its strings past 4 GB",
              help != NULLHANDLE && hi->ulReturnCode == 0 && hi->pszHelpWindowTitle == f + 0xD200);
        if (help) {
            PHELPTABLE table = (PHELPTABLE)(f + 0xD400);
            strcpy(f + 0xD300, "WPHELP.HLP");
            strcpy(f + 0xD200, "WPNOSUCH");
            check("HM_SET_HELP_LIBRARY_NAME and HM_SET_HELP_WINDOW_TITLE with their strings past 4 GB",
                  WinSendMsg(help, HM_SET_HELP_LIBRARY_NAME, MPFROMP(f + 0xD300), 0) == 0
                  && WinSendMsg(help, HM_SET_HELP_WINDOW_TITLE, MPFROMP(f + 0xD200), 0) == 0
                  && LONGFROMMR(WinSendMsg(help, HM_DISPLAY_HELP, MPFROMP(f + 0xD200), MPFROMSHORT(HM_PANELNAME))) == HMERR_PANEL_NOT_FOUND);
            /* Read when help is asked for: no window is, so no item is
               found; without the table there would be none to look in. */
            memset(table, 0, 2 * sizeof *table);
            table->idAppWindow = 77;
            table->idExtPanel = 1;
            check("HM_CREATE_HELP_TABLE with its table past 4 GB",
                  LONGFROMMR(WinSendMsg(help, HM_EXT_HELP, 0, 0)) == HMERR_HELPTABLE_UNDEFINE
                  && WinSendMsg(help, HM_CREATE_HELP_TABLE, MPFROMP(table), 0) == 0
                  && LONGFROMMR(WinSendMsg(help, HM_EXT_HELP, 0, 0)) == HMERR_HELPITEM_NOT_FOUND);
            WinDestroyHelpInstance(help);
        }
    }
    /* Round twenty-nine: WinSetFileIcon's ICONINFO, laid out otherwise
       in a WE program, is converted, and may lie in the area with the
       icon file's name it holds. */
    {
        PICONINFO ii = (PICONINFO)(f + 0xDFF0);        /* across two pages */
        HFILE hf = 0;
        ULONG action = 0;
        BOOL made = DosOpen("C:\\WEICON.TMP", &hf, &action, 0, FILE_NORMAL,
                            OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                            OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR;
        if (made) DosClose(hf);
        strcpy(f + 0xE100, "C:\\WEICON.TMP");
        strcpy(f + 0xE200, "C:\\NOSUCH.ICO");
        memset(ii, 0, sizeof(*ii));
        ii->cb = sizeof(*ii);
        ii->fFormat = ICON_CLEAR;
        check("WinSetFileIcon with its ICONINFO past 4 GB", made && WinSetFileIcon(f + 0xE100, ii));
        ii->fFormat = ICON_FILE;
        ii->pszFileName = f + 0xE200;
        /* A file that is not there, then one that is there and is no
           icon: two answers only a name that was read can give. */
        check("... and its icon file's name read there: no such file",
              !WinSetFileIcon(f + 0xE100, ii) && ERRORIDERROR(WinGetLastError(hab)) == PMERR_RESOURCE_NOT_FOUND
              && (strcpy(f + 0xE200, "C:\\WEICON.TMP"), !WinSetFileIcon(f + 0xE100, ii))
              && ERRORIDERROR(WinGetLastError(hab)) == PMERR_INVALID_PARAMETERS);
        DosDelete("C:\\WEICON.TMP");
    }
    /* ... and WinCreateWindow's control data and presentation
       parameters: a program's class gets its own pointers back whole in
       WM_CREATE, a built-in class reads them where they are. */
    {
        /* A PRESPARAMS block: its length, then one parameter's id,
           length and value. */
        ULONG *pp = (ULONG *)(f + 0x13FF4);            /* across two pages */
        PSBCDATA sb = (PSBCDATA)(f + 0x14FFA);
        ULONG *data = (ULONG *)(f + 0x15000);
        RGB2 red = { 0, 0, 255, 0 }, got = { 0, 0, 0, 0 };
        HWND own, bar;
        pp[0] = sizeof(ULONG) * 2 + sizeof(RGB2);
        pp[1] = PP_FOREGROUNDCOLOR;
        pp[2] = sizeof(RGB2);
        memcpy(&pp[3], &red, sizeof red);
        data[0] = 8;
        data[1] = 0xC0FFEE;
        own = WinCreateWindow(HWND_DESKTOP, f, "", 0, 0, 0, 1, 1, HWND_DESKTOP, HWND_TOP, 80, data, pp);
        check("WinCreateWindow with its control data and presentation parameters past 4 GB, whole in WM_CREATE",
              own != NULLHANDLE && far_create_mp1 == (PVOID)data && far_create_ctl == (PVOID)data
              && far_create_pres == (PVOID)pp);
        check("... the presentation parameters read there",
              WinQueryPresParam(own, PP_FOREGROUNDCOLOR, 0, NULL, sizeof got, &got, 0) == sizeof got
              && memcmp(&got, &red, sizeof red) == 0);
        memset(sb, 0, sizeof(*sb));
        sb->cb = sizeof(*sb);
        sb->posFirst = 0;
        sb->posLast = 100;
        sb->posThumb = 42;
        bar = WinCreateWindow(HWND_DESKTOP, WC_SCROLLBAR, "", SBS_HORZ, 0, 0, 100, 16, HWND_DESKTOP, HWND_TOP, 81, sb, pp);
        memset(&got, 0, sizeof got);
        check("... and a scroll bar's SBCDATA and colour read there",
              bar != NULLHANDLE && SHORT1FROMMR(WinSendMsg(bar, SBM_QUERYPOS, 0, 0)) == 42
              && WinQueryPresParam(bar, PP_FOREGROUNDCOLOR, 0, NULL, sizeof got, &got, 0) == sizeof got
              && memcmp(&got, &red, sizeof red) == 0);
        if (own) WinDestroyWindow(own);
        if (bar) WinDestroyWindow(bar);
    }
    /* ... and the standard dialogs' structures with the strings they
       name: read there when the dialog opens, the font's family written
       there when it ends. */
    {
        PFILEDLG fd = (PFILEDLG)(f + 0xEFF0);          /* across two pages */
        PFONTDLG fn = (PFONTDLG)(f + 0x10FF0);
        HFILE hf = 0;
        ULONG action = 0;
        if (DosOpen("C:\\WEFILE.TXT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
                    OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR) DosClose(hf);
        memset(fd, 0, sizeof(*fd));
        fd->cbSize = sizeof(*fd);
        fd->fl = FDS_OPEN_DIALOG | FDS_CENTER;
        strcpy(f + 0x12000, "Pick one past 4 GB");
        fd->pszTitle = f + 0x12000;
        fd->pfnDlgProc = far_file_proc;
        strcpy(fd->szFullFile, "C:\\*");
        check("WinFileDlg with its FILEDLG and its title past 4 GB",
              WinFileDlg(HWND_DESKTOP, HWND_DESKTOP, fd) != NULLHANDLE && strcmp(far_dlg_title, "Pick one past 4 GB") == 0
              && fd->lReturn == DID_OK && strcmp(fd->szFullFile, "C:\\WEFILE.TXT") == 0 && fd->pszTitle == f + 0x12000);
        memset(fn, 0, sizeof(*fn));
        fn->cbSize = sizeof(*fn);
        fn->fl = FNTS_CENTER;
        memset(f + 0x12FF8, 0, 64);
        fn->pszFamilyname = f + 0x12FF8;               /* across two pages */
        fn->usFamilyBufLen = 64;
        fn->fxPointSize = MAKEFIXED(10, 0);
        fn->pfnDlgProc = font_proc;
        check("WinFontDlg with its FONTDLG past 4 GB, the family written there",
              WinFontDlg(HWND_DESKTOP, HWND_DESKTOP, fn) != NULLHANDLE && fn->lReturn == DID_OK && f[0x12FF8] != 0
              && strlen(f + 0x12FF8) > 6);
    }
    /* The controls' structures of round thirty-four, all of each in the area. */
    check("a notebook page's BOOKPAGEINFO and its strings past 4 GB", notebook_ok(f + 0x20000));
    check("a spin button's array and its strings past 4 GB", spin_ok(f + 0x21000));
    check("an MLE's transfer buffer, IPT, count and MLE_SEARCHDATA past 4 GB", mle_ok(f + 0x22000));
    check("a slider's scale text, a circular slider's SHORTs and CSBITMAPDATA past 4 GB", sliders_ok(f + 0x23000));
    check("WinBroadcastMsg(BMSG_SEND) gives a built-in window its pointer past 4 GB", broadcast_ok(f + 0x24000));
    /* No memory there: the handler's own answer, as for an address below
       4 GB that is none (it was refused at the call's boundary). */
    low_bare = 0;
    check("a string in memory not committed answers as one below 4 GB does",
          DosAllocMem(&low_bare, 4096, PAG_READ | PAG_WRITE) == NO_ERROR
          && WinSetWindowText(hwnd, f + 0x2100)
          && WinSetWindowText(hwnd, (PCSZ)bare) == WinSetWindowText(hwnd, (PCSZ)low_bare)
          && WinQueryWindowTextLength(hwnd) == 0);
    DosFreeMem(low_bare);
    far_atom_name = 0;
    far_inner_rect = 0;
    WinDeleteAtom(WinQuerySystemAtomTable(), far_atom);
    WinDestroyWindow(hwnd);
    WinDestroyWindow(frame);
    DosFreeMem(bare);
    DosFreeMem(far);
}

/* A pointer past 4 GB outside the high-memory window: no call can pass
 * it, so each is refused before it runs (ADR-0188 addendum 7). */
#define UNREACHABLE ((void *)0x7f0000000000ULL)

static void refused_checks(HAB hab)
{
    ULONG n = 0;

    check("a refused WinCreateHelpInstance is NULLHANDLE with PMERR_INVALID_PARAMETERS",
          WinCreateHelpInstance(hab, (PHELPINIT)UNREACHABLE) == NULLHANDLE
          && ERRORIDERROR(WinGetLastError(hab)) == PMERR_INVALID_PARAMETERS);
    check("a refused WinQueryWindowText is 0 with PMERR_INVALID_PARAMETERS",
          WinQueryWindowText(HWND_DESKTOP, 8, (PCH)UNREACHABLE) == 0
          && ERRORIDERROR(WinGetLastError(hab)) == PMERR_INVALID_PARAMETERS);
    check("a refused DosWrite is ERROR_INVALID_PARAMETER",
          DosWrite(1, UNREACHABLE, 1, &n) == ERROR_INVALID_PARAMETER);
    /* The C++ unwinder's calls (ADR-0207, WE programs since the round nine
     * follow-ups): outside any call into the program there is no call to
     * name, and they return to 64-bit code (code review 2026-12-17). */
    check("WrpLeaveCallback outside a call is ERROR_INVALID_PARAMETER", WrpLeaveCallback(0x1000) == ERROR_INVALID_PARAMETER);
    check("WrpQueryCallbackCaller outside a call is ERROR_INVALID_PARAMETER",
          WrpQueryCallbackCaller(0x1000, &n, &n) == ERROR_INVALID_PARAMETER);
}

int main(void)
{
    HAB hab = WinInitialize(0);
    HMQ hmq = WinCreateMsgQueue(hab, 0);
    ULONG flags = FCF_TITLEBAR | FCF_SHELLPOSITION | FCF_SYSMENU | FCF_SIZEBORDER;
    HWND client = NULLHANDLE, frame;
    QMSG qmsg;
    MRESULT r;

    check("QMSG is 40 bytes", sizeof(QMSG) == 40);
    check("WinInitialize / WinCreateMsgQueue", hab != NULLHANDLE && hmq != NULLHANDLE);
    check("WinRegisterClass with a 64-bit window procedure", WinRegisterClass(hab, "WeClient", client_proc, CS_SIZEREDRAW, 0));
    frame = WinCreateStdWindow(HWND_DESKTOP, WS_VISIBLE, &flags, "WeClient", "WE PM", 0, NULLHANDLE, 0, &client);
    check("WinCreateStdWindow calls WM_CREATE", frame != NULLHANDLE && client != NULLHANDLE && created == 1);
    check("... with a 64-bit CREATESTRUCT in mp2", create_ok);
    r = WinSendMsg(client, WM_USER + 1, MPFROMLONG(0x1234), MPFROMLONG(0x5678));
    check("WinSendMsg: MPARAMs in, the MRESULT back", LONGFROMMR(r) == 0xABCD && user_seen);
    while (WinGetMsg(hab, &qmsg, NULLHANDLE, 0, 0)) WinDispatchMsg(hab, &qmsg);
    check("the posted message through WinGetMsg / WinDispatchMsg", posted_seen == 1);
    check("WM_PAINT drew with GPI", painted >= 1);
    check("WinDestroyWindow calls WM_DESTROY", WinDestroyWindow(frame) && destroyed >= 1);
    structure_checks(hab);
    struct_w1_checks(hab);
    hook_checks(hab, hmq);
    transfer_checks(hab);
    refused_checks(hab);
    params_checks(hab);
    control_structure_checks();
    far_string_checks(hab);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    {
        char line[48] = "we_pm_test: done ";
        char *p = line + strlen(line);
        *p++ = (char)('0' + passed / 10); *p++ = (char)('0' + passed % 10); *p++ = '/';
        *p++ = (char)('0' + total / 10); *p++ = (char)('0' + total % 10); *p++ = '\n'; *p = 0;
        say(line);
    }
    return passed == total ? 0 : 1;
}
