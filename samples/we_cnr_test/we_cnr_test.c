/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_cnr_test - a container in a WE PM program (round seven W3): its
 * structures at the program's width, with 8-byte pointers. Records and
 * field infos allocated (cb, the preccNextRecord / pNextFieldInfo chains),
 * inserted with a RECORDINSERT / FIELDINFOINSERT, queried; a record's text
 * and a search string above 4 GB (DosAllocMem with OBJ_ANY); CNRINFO set
 * and queried, its title pointer above 4 GB coming back whole; and the
 * notifications the owner gets: CN_EMPHASIS (NOTIFYRECORDEMPHASIS),
 * CN_BEGINEDIT / CN_ENDEDIT (CNREDITDATA, ppszText the record's pszText),
 * WM_DRAWITEM of an owner-drawn container (OWNERITEM.hItem to a
 * CNRDRAWITEMINFO); CM_QUERYRECORDRECT; CM_SORTRECORD calling the
 * program's comparison with its records and a pStorage above 4 GB, given
 * back whole (round eight W3), and CM_FILTER calling the filter with it.
 * A second container gets the structures and arrays its messages name
 * from the reservation area (round thirty-four).
 * Each check prints an ok / FAIL line through
 * DosWrite, then "done N/M". */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <string.h>

#define CNR_ID 100
#define WM_STEP2 (WM_USER + 1)
#define WM_REPORT (WM_USER + 2)

typedef struct _MYREC {
    RECORDCORE core;
    PSZ pszSize;
} MYREC, *PMYREC;

static int passed, total;
static HWND cnr;
static PMYREC rec[3];
static char *high;
static int emphasis_ok, begin_ok, end_ok, drawn_ok, drawn;
static int compared, compare_ok;
static char storage_cookie;
static PVOID expected_storage;
static int filtered, filter_ok;

static void say(const char *s)
{
    ULONG n;
    DosWrite(1, (PVOID)s, strlen(s), &n);
}

static void check(const char *what, int ok)
{
    total++;
    if (ok) passed++;
    say("we_cnr_test: ");
    say(what);
    say(ok ? ": ok\n" : ": FAIL\n");
}

static int is_ours(PVOID p)
{
    return p == rec[0] || p == rec[1] || p == rec[2];
}

/* Shows every record: the filter gets each record and pStorage whole. */
static BOOL APIENTRY keep_all(PRECORDCORE r, PVOID storage)
{
    filtered++;
    if (!is_ours(r) || storage != expected_storage) filter_ok = 0;
    return TRUE;
}

/* Descending by text: the comparison gets two of the records and pStorage. */
static SHORT APIENTRY compare(PRECORDCORE a, PRECORDCORE b, PVOID storage)
{
    compared++;
    if (!is_ours(a) || !is_ours(b) || storage != expected_storage) compare_ok = 0;
    return (SHORT)-strcmp((const char *)a->pszText, (const char *)b->pszText);
}

static MRESULT EXPENTRY client_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    switch (msg) {
    case WM_CONTROL:
        if (SHORT1FROMMP(mp1) != CNR_ID) break;
        switch (SHORT2FROMMP(mp1)) {
        case CN_EMPHASIS: {
            PNOTIFYRECORDEMPHASIS n = (PNOTIFYRECORDEMPHASIS)PVOIDFROMMP(mp2);
            if (n->hwndCnr == cnr && n->pRecord == &rec[1]->core && n->fEmphasisMask == CRA_SELECTED) emphasis_ok = 1;
            return 0;
        }
        case CN_BEGINEDIT: {
            PCNREDITDATA e = (PCNREDITDATA)PVOIDFROMMP(mp2);
            begin_ok = e->cb == sizeof(CNREDITDATA) && e->hwndCnr == cnr && e->pRecord == &rec[0]->core
                       && e->pFieldInfo == NULL && e->ppszText == &rec[0]->core.pszText;
            return 0;
        }
        case CN_ENDEDIT: {
            PCNREDITDATA e = (PCNREDITDATA)PVOIDFROMMP(mp2);
            end_ok = e->pRecord == &rec[0]->core && e->ppszText == &rec[0]->core.pszText;
            return 0;
        }
        }
        return 0;
    case WM_DRAWITEM: {
        POWNERITEM oi = (POWNERITEM)PVOIDFROMMP(mp2);
        PCNRDRAWITEMINFO di = (PCNRDRAWITEMINFO)(ULONG_PTR)oi->hItem;
        if (SHORT1FROMMP(mp1) == CNR_ID && oi->hwnd == cnr) {
            drawn++;
            /* The title has no record. */
            if (di && di->pFieldInfo == NULL
                && (oi->idItem == CMA_CNRTITLE ? di->pRecord == NULL : is_ours(di->pRecord))) drawn_ok++;
        }
        return (MRESULT)FALSE;   /* the container draws it */
    }
    case WM_STEP2: {
        CNREDITDATA ed;
        QUERYRECORDRECT q;
        RECTL rcl;
        /* CN_EMPHASIS. */
        WinSendMsg(cnr, CM_SETRECORDEMPHASIS, MPFROMP(rec[1]), MPFROM2SHORT(TRUE, CRA_SELECTED));
        /* A direct edit of the first record's text. */
        memset(&ed, 0, sizeof ed);
        ed.cb = sizeof ed;
        ed.hwndCnr = cnr;
        ed.pRecord = &rec[0]->core;
        ed.id = CID_LEFTDVWND;
        check("CM_OPENEDIT with a CNREDITDATA", WinSendMsg(cnr, CM_OPENEDIT, MPFROMP(&ed), 0) != 0);
        WinSendMsg(cnr, CM_CLOSEEDIT, 0, 0);
        /* CM_QUERYRECORDRECT. */
        memset(&q, 0, sizeof q);
        q.cb = sizeof q;
        q.pRecord = &rec[2]->core;
        q.fsExtent = CMA_TEXT;
        memset(&rcl, 0, sizeof rcl);
        check("CM_QUERYRECORDRECT with a QUERYRECORDRECT",
              WinSendMsg(cnr, CM_QUERYRECORDRECT, MPFROMP(&rcl), MPFROMP(&q)) != 0 && rcl.xRight > rcl.xLeft);
        /* Owner drawing. */
        WinInvalidateRect(cnr, NULL, FALSE);
        WinUpdateWindow(cnr);
        /* Sorting through the program's comparison. */
        compare_ok = 1;
        expected_storage = &storage_cookie;
        check("CM_SORTRECORD", WinSendMsg(cnr, CM_SORTRECORD, MPFROMP((PVOID)compare), MPFROMP(&storage_cookie)) != 0);
        expected_storage = high + 2048;
        check("CM_SORTRECORD with a pStorage above 4 GB",
              WinSendMsg(cnr, CM_SORTRECORD, MPFROMP((PVOID)compare), MPFROMP(high + 2048)) != 0);
        filter_ok = 1;
        WinGetLastError(0);
        check("CM_FILTER with a pStorage above 4 GB",
              WinSendMsg(cnr, CM_FILTER, MPFROMP((PVOID)keep_all), MPFROMP(high + 2048)) == 0
              && (WinGetLastError(0) & 0xFFFF) == PMERR_NO_FILTERED_ITEMS);
        WinPostMsg(hwnd, WM_REPORT, 0, 0);
        return 0;
    }
    case WM_REPORT: {
        PRECORDCORE first = (PRECORDCORE)WinSendMsg(cnr, CM_QUERYRECORD, 0, MPFROM2SHORT(CMA_FIRST, CMA_ITEMORDER));
        check("CN_EMPHASIS's NOTIFYRECORDEMPHASIS", emphasis_ok);
        check("CN_BEGINEDIT's CNREDITDATA", begin_ok);
        check("CN_ENDEDIT's CNREDITDATA", end_ok);
        check("WM_DRAWITEM's CNRDRAWITEMINFO", drawn > 0 && drawn_ok == drawn);
        check("the comparison got the records and pStorage, whole above 4 GB", compared > 0 && compare_ok);
        check("the filter got each record and pStorage, whole above 4 GB", filtered == 3 && filter_ok);
        check("sorted: gamma first", first == &rec[2]->core);
        {
            char line[64];
            char *p = line;
            const char *t = "we_cnr_test: done ";
            while (*t) *p++ = *t++;
            if (passed >= 10) *p++ = (char)('0' + passed / 10);
            *p++ = (char)('0' + passed % 10);
            *p++ = '/';
            if (total >= 10) *p++ = (char)('0' + total / 10);
            *p++ = (char)('0' + total % 10);
            *p++ = '\n';
            *p = 0;
            say(line);
        }
        WinPostMsg(hwnd, WM_QUIT, 0, 0);
        return 0;
    }
    case WM_PAINT: {
        RECTL r;
        HPS hps = WinBeginPaint(hwnd, NULLHANDLE, &r);
        WinFillRect(hps, &r, CLR_PALEGRAY);
        WinEndPaint(hps);
        return 0;
    }
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

/* The structures and arrays a container's messages name, all in the
 * reservation area (round thirty-four): they were read through a
 * 32-bit address, so none was memory. */
static void area_checks(HWND client)
{
    char *f = NULL;
    HWND c2;
    PRECORDCORE a, b;
    PCNRINFO ci;
    PRECORDINSERT ri;
    PSEARCHSTRING ss;
    PQUERYRECORDRECT qr;
    PQUERYRECFROMRECT qf;
    PRECTL rc;
    PRECORDCORE *array;
    int ok;

    if (DosAllocMem((PPVOID)&f, 0x10000, PAG_COMMIT | PAG_READ | PAG_WRITE | WRP_OBJ_AREA) != NO_ERROR
        || (ULONG_PTR)f < 0x8000000000UL) {
        say("we_cnr_test: skipped: no reservation area\n");
        return;
    }
    c2 = WinCreateWindow(client, WC_CONTAINER, "", WS_VISIBLE | CCS_SINGLESEL, 10, 10, 320, 200,
                         NULLHANDLE, HWND_TOP, CNR_ID + 1, NULL, NULL);
    a = (PRECORDCORE)WinSendMsg(c2, CM_ALLOCRECORD, 0, MPFROMSHORT(2));
    b = a ? a->preccNextRecord : NULL;
    if (!b) { check("a second container's records", 0); return; }
    strcpy(f + 0x100, "one");
    strcpy(f + 0x140, "two");
    a->pszIcon = a->pszText = a->pszName = a->pszTree = (PSZ)(f + 0x100);
    b->pszIcon = b->pszText = b->pszName = b->pszTree = (PSZ)(f + 0x140);

    ci = (PCNRINFO)(f + 0x200);
    memset(ci, 0, sizeof *ci);
    ci->cb = sizeof *ci;
    ci->flWindowAttr = CV_TEXT;
    ok = WinSendMsg(c2, CM_SETCNRINFO, MPFROMP(ci), MPFROMLONG(CMA_FLWINDOWATTR)) != 0;
    ri = (PRECORDINSERT)(f + 0x400);
    memset(ri, 0, sizeof *ri);
    ri->cb = sizeof *ri;
    ri->pRecordOrder = (PRECORDCORE)CMA_END;
    ri->fInvalidateRecord = TRUE;
    ri->zOrder = CMA_TOP;
    ri->cRecordsInsert = 2;
    check("CM_SETCNRINFO and CM_INSERTRECORD with their structures past 4 GB",
          ok && LONGFROMMR(WinSendMsg(c2, CM_INSERTRECORD, MPFROMP(a), MPFROMP(ri))) == 2);

    ss = (PSEARCHSTRING)(f + 0x500);
    memset(ss, 0, sizeof *ss);
    ss->cb = sizeof *ss;
    strcpy(f + 0x540, "tw");
    ss->pszSearch = (PSZ)(f + 0x540);
    ss->fsPrefix = TRUE;
    ss->usView = CV_TEXT;
    check("CM_SEARCHSTRING with its SEARCHSTRING past 4 GB",
          (PRECORDCORE)WinSendMsg(c2, CM_SEARCHSTRING, MPFROMP(ss), MPFROMLONG(CMA_FIRST)) == b);

    qr = (PQUERYRECORDRECT)(f + 0x600);
    rc = (PRECTL)(f + 0x640);
    memset(qr, 0, sizeof *qr);
    memset(rc, 0, sizeof *rc);
    qr->cb = sizeof *qr;
    qr->pRecord = b;
    qr->fsExtent = CMA_TEXT;
    ok = WinSendMsg(c2, CM_QUERYRECORDRECT, MPFROMP(rc), MPFROMP(qr)) != 0 && rc->xRight > rc->xLeft;
    /* The record lying in that rectangle, asked by a QUERYRECFROMRECT. */
    qf = (PQUERYRECFROMRECT)(f + 0x680);
    qf->cb = sizeof *qf;
    qf->rect = *rc;
    qf->fsSearch = CMA_PARTIAL;
    check("CM_QUERYRECORDRECT and CM_QUERYRECORDFROMRECT with their structures past 4 GB",
          ok && (PRECORDCORE)WinSendMsg(c2, CM_QUERYRECORDFROMRECT, MPFROMLONG(CMA_FIRST), MPFROMP(qf)) == b);

    array = (PRECORDCORE *)(f + 0x700);
    array[0] = b;
    check("CM_INVALIDATERECORD and CM_REMOVERECORD with their array past 4 GB",
          WinSendMsg(c2, CM_INVALIDATERECORD, MPFROMP(array), MPFROM2SHORT(1, CMA_TEXTCHANGED)) != 0
          && LONGFROMMR(WinSendMsg(c2, CM_REMOVERECORD, MPFROMP(array), MPFROM2SHORT(1, 0))) == 1
          && (PRECORDCORE)WinSendMsg(c2, CM_QUERYRECORD, MPFROMP(a), MPFROM2SHORT(CMA_NEXT, CMA_ITEMORDER)) == NULL);
    WinDestroyWindow(c2);
}

/* Round thirty-six: a title a container keeps is a stand-in, kept by
 * the container and released when it is destroyed. More titles than the
 * table of stand-ins has (65536), all in one object of the area that
 * lives on, set on containers made and destroyed one after another:
 * none is refused. */
#define KEEPER_CONTAINERS 70
#define TITLES_EACH 1000

static void keeper_checks(HWND client)
{
    char *f = NULL;
    PCNRINFO ci;
    CNRINFO back;
    HWND c = NULLHANDLE;
    int i, j, ok = 1;

    if (DosAllocMem((PPVOID)&f, 0x100000, PAG_COMMIT | PAG_READ | PAG_WRITE | WRP_OBJ_AREA) != NO_ERROR
        || (ULONG_PTR)f < 0x8000000000UL) {
        say("we_cnr_test: skipped: no reservation area\n");
        return;
    }
    ci = (PCNRINFO)f;
    for (i = 0; i < KEEPER_CONTAINERS && ok; i++) {
        c = WinCreateWindow(client, WC_CONTAINER, "", 0, 0, 0, 100, 100,
                            NULLHANDLE, HWND_TOP, CNR_ID + 2, NULL, NULL);
        if (!c) { ok = 0; break; }
        for (j = 0; j < TITLES_EACH && ok; j++) {
            char *title = f + 0x1000 + ((ULONG)i * TITLES_EACH + j) * 8;
            title[0] = 'T';
            title[1] = 0;
            memset(ci, 0, sizeof *ci);
            ci->cb = sizeof *ci;
            ci->pszCnrTitle = (PSZ)title;
            ok = WinSendMsg(c, CM_SETCNRINFO, MPFROMP(ci), MPFROMLONG(CMA_CNRTITLE)) != 0;
        }
        if (ok && i == KEEPER_CONTAINERS - 1) {
            memset(&back, 0, sizeof back);
            ok = LONGFROMMR(WinSendMsg(c, CM_QUERYCNRINFO, MPFROMP(&back), MPFROMSHORT(sizeof back))) != 0
                 && back.pszCnrTitle == (PSZ)(f + 0x1000 + ((ULONG)i * TITLES_EACH + TITLES_EACH - 1) * 8);
        }
        WinDestroyWindow(c);
    }
    check("70000 titles past 4 GB on containers made and destroyed: none refused", ok);
    DosFreeMem(f);
}

int main(void)
{
    HAB hab = WinInitialize(0);
    HMQ hmq = WinCreateMsgQueue(hab, 0);
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER;
    HWND client = NULLHANDLE, frame;
    QMSG qmsg;
    PVOID mem = NULL;
    RECORDINSERT ri;
    FIELDINFOINSERT fii;
    CNRINFO ci;
    SEARCHSTRING ss;
    PFIELDINFO fi;
    PRECORDCORE first;
    static const char *texts[3] = { "alpha", "beta", NULL };
    int i;

    WinRegisterClass(hab, "WeCnr", client_proc, CS_SIZEREDRAW, 0);
    frame = WinCreateStdWindow(HWND_DESKTOP, WS_VISIBLE, &flags, "WeCnr", "WE container", 0, NULLHANDLE, 0, &client);
    WinSetWindowPos(frame, HWND_TOP, 40, 40, 360, 260, SWP_MOVE | SWP_SIZE | SWP_SHOW);
    cnr = WinCreateWindow(client, WC_CONTAINER, "", WS_VISIBLE | CCS_SINGLESEL, 10, 10, 320, 200,
                          client, HWND_TOP, CNR_ID, NULL, NULL);
    check("WinCreateWindow(WC_CONTAINER)", cnr != NULLHANDLE);
    check("DosAllocMem(OBJ_ANY) above 4 GB",
          DosAllocMem(&mem, 4096, PAG_READ | PAG_WRITE | PAG_COMMIT | OBJ_ANY) == 0 && (ULONG_PTR)mem > 0xFFFFFFFFUL);
    high = mem;
    strcpy(high, "gamma");
    strcpy(high + 64, "gam");
    strcpy(high + 128, "Title above");
    strcpy(high + 192, "large");

    /* Records: three, the core and a PSZ of the program's. */
    rec[0] = (PMYREC)WinSendMsg(cnr, CM_ALLOCRECORD, MPFROMLONG(sizeof(MYREC) - sizeof(RECORDCORE)), MPFROMSHORT(3));
    check("CM_ALLOCRECORD's cb is sizeof(RECORDCORE)", rec[0] && rec[0]->core.cb == sizeof(RECORDCORE));
    rec[1] = rec[0] ? (PMYREC)rec[0]->core.preccNextRecord : NULL;
    rec[2] = rec[1] ? (PMYREC)rec[1]->core.preccNextRecord : NULL;
    check("the records are chained", rec[2] && rec[2]->core.preccNextRecord == NULL);
    texts[2] = high;
    for (i = 0; i < 3 && rec[2]; i++) {
        rec[i]->core.pszIcon = rec[i]->core.pszText = rec[i]->core.pszName = rec[i]->core.pszTree = (PSZ)texts[i];
        rec[i]->pszSize = (PSZ)(high + 192);
    }
    memset(&ri, 0, sizeof ri);
    ri.cb = sizeof ri;
    ri.pRecordOrder = (PRECORDCORE)CMA_END;
    ri.pRecordParent = NULL;
    ri.fInvalidateRecord = TRUE;
    ri.zOrder = CMA_TOP;
    ri.cRecordsInsert = 3;
    check("CM_INSERTRECORD with a RECORDINSERT", LONGFROMMR(WinSendMsg(cnr, CM_INSERTRECORD, MPFROMP(rec[0]), MPFROMP(&ri))) == 3);
    first = (PRECORDCORE)WinSendMsg(cnr, CM_QUERYRECORD, 0, MPFROM2SHORT(CMA_FIRST, CMA_ITEMORDER));
    check("CM_QUERYRECORD", first == &rec[0]->core
          && (PRECORDCORE)WinSendMsg(cnr, CM_QUERYRECORD, MPFROMP(first), MPFROM2SHORT(CMA_NEXT, CMA_ITEMORDER)) == &rec[1]->core);

    /* CNRINFO: the text view, owner drawn, a title above 4 GB. */
    memset(&ci, 0, sizeof ci);
    ci.cb = sizeof ci;
    ci.flWindowAttr = CV_TEXT | CA_OWNERDRAW | CA_CONTAINERTITLE;
    ci.pszCnrTitle = (PSZ)(high + 128);
    check("CM_SETCNRINFO", WinSendMsg(cnr, CM_SETCNRINFO, MPFROMP(&ci), MPFROMLONG(CMA_FLWINDOWATTR | CMA_CNRTITLE)) != 0);
    memset(&ci, 0, sizeof ci);
    check("CM_QUERYCNRINFO",
          LONGFROMMR(WinSendMsg(cnr, CM_QUERYCNRINFO, MPFROMP(&ci), MPFROMLONG(sizeof ci))) == (LONG)sizeof ci
          && ci.cb == sizeof ci && ci.cRecords == 3 && ci.pszCnrTitle == (PSZ)(high + 128)
          && ci.flWindowAttr == (CV_TEXT | CA_OWNERDRAW | CA_CONTAINERTITLE));

    /* A search for text above 4 GB, by a string above 4 GB. */
    memset(&ss, 0, sizeof ss);
    ss.cb = sizeof ss;
    ss.pszSearch = (PSZ)(high + 64);
    ss.fsPrefix = TRUE;
    ss.fsCaseSensitive = FALSE;
    ss.usView = CV_TEXT;
    check("CM_SEARCHSTRING with a SEARCHSTRING",
          (PRECORDCORE)WinSendMsg(cnr, CM_SEARCHSTRING, MPFROMP(&ss), MPFROMLONG(CMA_FIRST)) == &rec[2]->core);

    /* Field infos. */
    fi = (PFIELDINFO)WinSendMsg(cnr, CM_ALLOCDETAILFIELDINFO, MPFROMSHORT(2), 0);
    check("CM_ALLOCDETAILFIELDINFO's cb and chain",
          fi && fi->cb == sizeof(FIELDINFO) && fi->pNextFieldInfo && fi->pNextFieldInfo->pNextFieldInfo == NULL);
    if (fi) {
        fi->flData = CFA_STRING | CFA_HORZSEPARATOR;
        fi->pTitleData = (PVOID)"Name";
        fi->offStruct = offsetof(RECORDCORE, pszText);
        fi->pNextFieldInfo->flData = CFA_STRING;
        fi->pNextFieldInfo->pTitleData = (PVOID)(high + 192);
        fi->pNextFieldInfo->offStruct = offsetof(MYREC, pszSize);
    }
    memset(&fii, 0, sizeof fii);
    fii.cb = sizeof fii;
    fii.pFieldInfoOrder = (PFIELDINFO)CMA_END;
    fii.fInvalidateFieldInfo = TRUE;
    fii.cFieldInfoInsert = 2;
    check("CM_INSERTDETAILFIELDINFO with a FIELDINFOINSERT",
          LONGFROMMR(WinSendMsg(cnr, CM_INSERTDETAILFIELDINFO, MPFROMP(fi), MPFROMP(&fii))) == 2
          && (PFIELDINFO)WinSendMsg(cnr, CM_QUERYDETAILFIELDINFO, 0, MPFROMSHORT(CMA_FIRST)) == fi);

    area_checks(client);
    keeper_checks(client);
    WinPostMsg(client, WM_STEP2, 0, 0);
    while (WinGetMsg(hab, &qmsg, NULLHANDLE, 0, 0)) WinDispatchMsg(hab, &qmsg);
    WinDestroyWindow(frame);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    return 0;
}
