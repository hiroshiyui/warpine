/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * pm_things.c - the windows, presentation spaces, bitmaps … that the PM's
 * calls need, for api_abuse_pm (ADR-0244)
 */
#include "abuse.h"
#include <stddef.h>
#include <stdio.h>
#include <string.h>

#define CLASS "Abused"
#define PROFILE "ABUSE.INI"
#define SIDE 32                     /* a bitmap's, and a pointer's */

static MRESULT EXPENTRY window(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_PAINT) {
        HPS hps = WinBeginPaint(hwnd, NULLHANDLE, NULL);
        WinEndPaint(hps);
        return 0;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

/* The thread's anchor block and message queue: what every PM thread has. */
void start_pm(THREAD *t)
{
    t->hab = WinInitialize(0);
    t->hmq = WinCreateMsgQueue(t->hab, 0);
    WinRegisterClass(t->hab, (PCSZ)CLASS, window, CS_SIZEREDRAW, 8);
}

void end_pm(THREAD *t)
{
    WinDestroyMsgQueue(t->hmq);
    WinTerminate(t->hab);
}

/* What came for this thread's windows, other threads' sends among it. */
void pump(THREAD *t)
{
    QMSG qmsg;
    for (int i = 0; i < 50 && WinPeekMsg(t->hab, &qmsg, NULLHANDLE, 0, 0, PM_REMOVE); i++) {
        if (qmsg.msg != WM_QUIT) WinDispatchMsg(t->hab, &qmsg);
    }
}

static HDC open_dc(THREAD *t, LONG type)
{
    DEVOPENSTRUC data;
    memset(&data, 0, sizeof data);
    data.pszDriverName = (PSZ)"DISPLAY";
    return DevOpenDC(t->hab, type, (PCSZ)"*", type == OD_METAFILE ? 2 : 0, type == OD_METAFILE ? (PDEVOPENDATA)&data : NULL, NULLHANDLE);
}

static HBITMAP bitmap(HPS hps, LONG height)
{
    BITMAPINFOHEADER2 head;
    memset(&head, 0, sizeof head);
    head.cbFix = sizeof head;
    head.cx = SIDE;
    head.cy = (ULONG)height;
    head.cPlanes = 1;
    head.cBitCount = 24;
    return GpiCreateBitmap(hps, &head, 0, NULL, NULL);
}

/* PM's control classes, and what one is made with. */
static const struct { unsigned char kind; PCSZ class; ULONG style; const char *text; } controls[] = {
    { T_BUTTON, WC_BUTTON, BS_AUTORADIOBUTTON, "~button" },
    { T_STATIC, WC_STATIC, SS_TEXT, "static" },
    { T_ENTRY, WC_ENTRYFIELD, ES_MARGIN | ES_AUTOSCROLL, "some words" },
    { T_LIST, WC_LISTBOX, LS_MULTIPLESEL, "" },
    { T_COMBO, WC_COMBOBOX, CBS_DROPDOWN, "chosen" },
    { T_MLE, WC_MLE, MLS_VSCROLL | MLS_HSCROLL | MLS_BORDER, "one line\nand another\n\tthe third" },
    { T_SCROLL, WC_SCROLLBAR, SBS_VERT, "" },
    { T_SPIN, WC_SPINBUTTON, SPBS_MASTER, "" },
    { T_CONTAINER, WC_CONTAINER, CCS_EXTENDSEL, "" },
    { T_NOTEBOOK, WC_NOTEBOOK, 0, "" },
    { T_SLIDER, WC_SLIDER, SLS_HORIZONTAL, "" },
    { T_CIRCULAR, WC_CIRCULARSLIDER, 0, "round" },
    { T_VALUESET, WC_VALUESET, VS_TEXT, "" },
    { T_TITLEBAR, WC_TITLEBAR, 0, "title" } };
#define CONTROLS ((int)(sizeof controls / sizeof controls[0]))
#define CONTROL_ID 90

int is_control(int kind)
{
    for (int i = 0; i < CONTROLS; i++) if (controls[i].kind == kind) return 1;
    return kind == T_MENU;
}

/* A container's contents: three records, one below another, two columns;
 * and the view after that of the container before it. */
static void fill_container(HWND h)
{
    static const ULONG views[] = { CV_ICON, CV_DETAIL | CA_DETAILSVIEWTITLES, CV_TREE | CV_ICON | CA_TREELINE, CV_TEXT | CV_FLOW, CV_NAME, CV_ICON | CV_GRID };
    static ULONG made;
    PRECORDCORE record = PVOIDFROMMR(WinSendMsg(h, CM_ALLOCRECORD, MPFROMLONG(8), MPFROMSHORT(3))), parent = NULL;
    PFIELDINFO column = PVOIDFROMMR(WinSendMsg(h, CM_ALLOCDETAILFIELDINFO, MPFROMSHORT(2), NULL)), last = column;
    FIELDINFOINSERT columns = { sizeof columns, (PFIELDINFO)CMA_END, FALSE, 2 };
    CNRINFO info;
    while (record) {
        PRECORDCORE next = record->preccNextRecord;
        RECORDINSERT in = { sizeof in, (PRECORDCORE)CMA_END, next ? NULL : parent, FALSE, CMA_TOP, 1 };
        record->preccNextRecord = NULL;
        record->pszIcon = record->pszText = record->pszName = record->pszTree = (PSZ)(next ? "record" : "below one");
        WinSendMsg(h, CM_INSERTRECORD, MPFROMP(record), MPFROMP(&in));
        parent = record;
        record = next;
    }
    for (; last; last = last->pNextFieldInfo) {
        last->flData = CFA_STRING;
        last->pTitleData = (PVOID)"column";
        last->offStruct = offsetof(RECORDCORE, pszText);
    }
    if (column) WinSendMsg(h, CM_INSERTDETAILFIELDINFO, MPFROMP(column), MPFROMP(&columns));
    memset(&info, 0, sizeof info);
    info.cb = sizeof info;
    info.flWindowAttr = views[made++ % (sizeof views / sizeof views[0])];
    WinSendMsg(h, CM_SETCNRINFO, MPFROMP(&info), MPFROMLONG(CMA_FLWINDOWATTR));
}

static ULONG_PTR control(THREAD *t, int which)
{
    int kind = controls[which].kind;
    HWND frame = (HWND)thing(t, T_FRAME), h;
    SLDCDATA slider = { sizeof slider, 10, 5, 10, 5 };
    VSCDATA values = { sizeof values, 2, 2 };
    PVOID data = kind == T_SLIDER ? (PVOID)&slider : kind == T_VALUESET ? (PVOID)&values : NULL;
    ULONG page;

    h = WinCreateWindow(frame, controls[which].class, (PCSZ)controls[which].text, controls[which].style | WS_VISIBLE, 5, 5, 150, 80,
                        frame, HWND_TOP, CONTROL_ID + (ULONG)which, data, NULL);
    switch (kind) {
    case T_LIST: case T_COMBO:
        for (int i = 0; i < 3; i++) WinSendMsg(h, LM_INSERTITEM, MPFROMSHORT(LIT_END), MPFROMP("an item"));
        break;
    case T_SPIN: WinSendMsg(h, SPBM_SETLIMITS, MPFROMLONG(50), MPFROMLONG(0)); break;
    case T_SCROLL: WinSendMsg(h, SBM_SETSCROLLBAR, MPFROMSHORT(3), MPFROM2SHORT(0, 10)); break;
    case T_VALUESET: WinSendMsg(h, VM_SETITEM, MPFROM2SHORT(1, 1), MPFROMP("one")); break;
    case T_CONTAINER: fill_container(h); break;
    case T_NOTEBOOK:
        WinSendMsg(h, BKM_SETDIMENSIONS, MPFROM2SHORT(40, 15), MPFROMSHORT(BKA_MAJORTAB));
        page = LONGFROMMR(WinSendMsg(h, BKM_INSERTPAGE, NULL, MPFROM2SHORT(BKA_MAJOR | BKA_STATUSTEXTON, BKA_LAST)));
        WinSendMsg(h, BKM_SETTABTEXT, MPFROMLONG(page), MPFROMP("tab"));
        break;
    default: break;
    }
    return (ULONG_PTR)h;
}

/* A record or a column of the container, in it or not. */
static ULONG_PTR of_container(THREAD *t, int kind)
{
    HWND h = (HWND)thing(t, T_CONTAINER);
    if (kind == T_RECORD || kind == T_NEWRECORD) {
        PRECORDCORE record = PVOIDFROMMR(WinSendMsg(h, CM_ALLOCRECORD, MPFROMLONG(8), MPFROMSHORT(1)));
        RECORDINSERT in = { sizeof in, (PRECORDCORE)CMA_END, NULL, TRUE, CMA_TOP, 1 };
        if (!record) return 0;
        record->pszIcon = record->pszText = record->pszName = record->pszTree = (PSZ)"record";
        if (kind == T_RECORD) WinSendMsg(h, CM_INSERTRECORD, MPFROMP(record), MPFROMP(&in));
        return (ULONG_PTR)record;
    } else {
        PFIELDINFO field = PVOIDFROMMR(WinSendMsg(h, CM_ALLOCDETAILFIELDINFO, MPFROMSHORT(1), NULL));
        FIELDINFOINSERT in = { sizeof in, (PFIELDINFO)CMA_END, TRUE, 1 };
        if (!field) return 0;
        field->flData = CFA_STRING;
        field->pTitleData = (PVOID)"column";
        field->offStruct = offsetof(RECORDCORE, pszText);
        if (kind == T_FIELD) WinSendMsg(h, CM_INSERTDETAILFIELDINFO, MPFROMP(field), MPFROMP(&in));
        return (ULONG_PTR)field;
    }
}

/* One of a kind of PM's; 0: none, or no PM kind. */
ULONG_PTR make_pm_thing(THREAD *t, int kind)
{
    SIZEL whole = { 0, 0 };

    for (int i = 0; i < CONTROLS; i++) if (controls[i].kind == kind) return control(t, i);
    switch (kind) {
    case T_HAB: return (ULONG_PTR)(t->hab = WinInitialize(0));
    case T_HMQ: {
        /* This thread's, made again after a call destroyed it. */
        HMQ h = WinCreateMsgQueue(t->hab, 0);
        if (h) t->hmq = h;
        return (ULONG_PTR)t->hmq;
    }
    case T_FRAME: {
        ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINMAX | FCF_NOBYTEALIGN;
        HWND client = NULLHANDLE, frame = WinCreateStdWindow(HWND_DESKTOP, 0, &flags, (PCSZ)CLASS, (PCSZ)"abused", 0, NULLHANDLE, 1, &client);
        if (frame) WinSetWindowPos(frame, HWND_TOP, 20, 20, 200, 120, SWP_SIZE | SWP_MOVE | SWP_SHOW);
        return (ULONG_PTR)frame;
    }
    case T_HWND:
        return (ULONG_PTR)WinCreateWindow((HWND)thing(t, T_FRAME), (PCSZ)CLASS, (PCSZ)"child", WS_VISIBLE, 10, 10, 60, 40,
                                          (HWND)thing(t, T_FRAME), HWND_TOP, 99, NULL, NULL);
    case T_RECORD: case T_NEWRECORD: case T_FIELD: case T_NEWFIELD: return of_container(t, kind);
    case T_IMWINDOW: {
        HWND field = (HWND)thing(t, T_ENTRY), h = NULLHANDLE;
        WinSetFocus(HWND_DESKTOP, field);
        return ImQueryDefaultIMWindow(field, &h) ? 0 : (ULONG_PTR)h;
    }
    case T_BOOKPAGE: return (ULONG)LONGFROMMR(WinSendMsg((HWND)thing(t, T_NOTEBOOK), BKM_QUERYPAGEID, NULL, MPFROM2SHORT(BKA_FIRST, 0)));
    case T_HDC: return (ULONG_PTR)open_dc(t, OD_MEMORY);
    case T_HPS: {
        /* One with segments, over a device context and a bitmap of its own. */
        HDC hdc = open_dc(t, OD_MEMORY);
        HPS hps = GpiCreatePS(t->hab, hdc, &whole, PU_PELS | GPIT_NORMAL | GPIA_ASSOC);
        if (!hps) { DevCloseDC(hdc); return 0; }
        GpiSetBitmap(hps, bitmap(hps, SIDE));
        return (ULONG_PTR)hps;
    }
    case T_HBITMAP: return (ULONG_PTR)bitmap((HPS)thing(t, T_HPS), SIDE);
    case T_HRGN: {
        RECTL box = { 1, 1, 20, 20 };
        return (ULONG_PTR)GpiCreateRegion((HPS)thing(t, T_HPS), 1, &box);
    }
    case T_HPAL: {
        ULONG colours[2] = { 0x000000, 0xFF8000 };
        return (ULONG_PTR)GpiCreatePalette(t->hab, 0, LCOLF_CONSECRGB, 2, colours);
    }
    case T_HPOINTER: {
        HBITMAP both = bitmap((HPS)thing(t, T_HPS), 2 * SIDE);
        HPOINTER h = WinCreatePointer(HWND_DESKTOP, both, TRUE, 0, 0);
        GpiDeleteBitmap(both);
        return (ULONG_PTR)h;
    }
    case T_HACCEL: {
        ACCELTABLE table;
        memset(&table, 0, sizeof table);
        table.cAccel = 1;
        table.codepage = 850;
        table.aaccel[0].fs = AF_CHAR | AF_CONTROL;
        table.aaccel[0].key = 'k';
        table.aaccel[0].cmd = 7;
        return (ULONG_PTR)WinCreateAccelTable(t->hab, &table);
    }
    case T_HMF: {
        HDC hdc = open_dc(t, OD_METAFILE);
        HPS hps = GpiCreatePS(t->hab, hdc, &whole, PU_PELS | GPIT_NORMAL | GPIA_ASSOC);
        POINTL to = { 9, 9 };
        GpiLine(hps, &to);
        GpiAssociate(hps, NULLHANDLE);
        GpiDestroyPS(hps);
        return (ULONG_PTR)DevCloseDC(hdc);
    }
    case T_HINI: return (ULONG_PTR)PrfOpenProfile(t->hab, (PCSZ)PROFILE);
    case T_HATOMTABLE: return (ULONG_PTR)WinCreateAtomTable(0, 0);
    case T_HENUM: return (ULONG_PTR)WinBeginEnumWindows(HWND_DESKTOP);
    case T_HLIB: return (ULONG_PTR)WinLoadLibrary(t->hab, (PCSZ)"PMWIN");
    case T_HSTR: return (ULONG_PTR)DrgAddStrHandle((PCSZ)"abused");
    case T_HSWITCH: {
        SWCNTRL entry;
        memset(&entry, 0, sizeof entry);
        entry.hwnd = (HWND)thing(t, T_FRAME);
        entry.uchVisibility = SWL_VISIBLE;
        entry.fbJump = SWL_JUMPABLE;
        strcpy(entry.szSwtitle, "abused");
        return (ULONG_PTR)WinAddSwitchEntry(&entry);
    }
    case T_HPROGRAM: {
        PROGDETAILS details;
        memset(&details, 0, sizeof details);
        details.Length = sizeof details;
        details.pszTitle = (PSZ)"abused";
        details.pszExecutable = (PSZ)SELF;
        return (ULONG_PTR)PrfAddProgram((HINI)thing(t, T_HINI), &details, NULLHANDLE);
    }
    case T_HSPL: {
        DEVOPENSTRUC data;
        memset(&data, 0, sizeof data);
        data.pszLogAddress = (PSZ)"PDF";
        data.pszDataType = (PSZ)"PM_Q_RAW";
        return (ULONG_PTR)SplQmOpen((PCSZ)"*", 4, (PQMOPENDATA)&data);
    }
    case T_DRAGINFO: {
        PDRAGINFO info = DrgAllocDraginfo(1);
        DRAGITEM item;
        memset(&item, 0, sizeof item);
        item.hwndItem = (HWND)thing(t, T_FRAME);
        item.hstrType = DrgAddStrHandle((PCSZ)"Plain Text");
        item.hstrRMF = DrgAddStrHandle((PCSZ)"<DRM_OS2FILE,DRF_TEXT>");
        item.hstrSourceName = item.hstrTargetName = DrgAddStrHandle((PCSZ)"ABUSE.DAT");
        item.hstrContainerName = DrgAddStrHandle((PCSZ)"C:\\");
        item.fsSupportedOps = DO_COPYABLE;
        if (info) DrgSetDragitem(info, &item, sizeof item, 0);
        return (ULONG_PTR)info;
    }
    case T_DRAGXFER: return (ULONG_PTR)DrgAllocDragtransfer(1);
    case T_MENU: {
        MENUITEM item;
        HWND menu = WinCreateWindow((HWND)thing(t, T_FRAME), WC_MENU, (PCSZ)"", 0, 0, 0, 0, 0, (HWND)thing(t, T_FRAME), HWND_TOP, 97, NULL, NULL);
        memset(&item, 0, sizeof item);
        item.iPosition = MIT_END;
        item.afStyle = MIS_TEXT;
        item.id = 5;
        WinSendMsg(menu, MM_INSERTITEM, MPFROMP(&item), MPFROMP("abused"));
        return (ULONG_PTR)menu;
    }
    case T_HELP: {
        HELPINIT init;
        HWND help;
        memset(&init, 0, sizeof init);
        init.cb = sizeof init;
        init.pszHelpWindowTitle = (PSZ)"help";
        help = WinCreateHelpInstance(t->hab, &init);
        if (help) WinAssociateHelpInstance(help, (HWND)thing(t, T_FRAME));
        return (ULONG_PTR)help;
    }
    case T_HDDF: return (ULONG_PTR)DdfInitialize((HWND)thing(t, T_HELP), 0, 0);
    default: return 0;
    }
}

/* Windows for their own threads to end. */
#define WAITING 64
static HWND waiting[WAITING];

static void others_window(HWND h)
{
    for (int i = 0; i < WAITING; i++) {
        HWND none = 0;
        if (__atomic_compare_exchange_n(&waiting[i], &none, h, 0, __ATOMIC_ACQ_REL, __ATOMIC_RELAXED)) return;
    }
}

void end_waiting(THREAD *t)
{
    for (int i = 0; i < WAITING; i++) {
        HWND h = __atomic_load_n(&waiting[i], __ATOMIC_ACQUIRE);
        if (h && (WinDestroyWindow(h) || !WinIsWindow(t->hab, h))) __atomic_compare_exchange_n(&waiting[i], &h, (HWND)0, 0, __ATOMIC_ACQ_REL, __ATOMIC_RELAXED);
    }
}

int pm_still_there(THREAD *t, int kind, ULONG_PTR h)
{
    return (kind != T_HWND && kind != T_FRAME && !is_control(kind)) || WinIsWindow(t->hab, (HWND)h);
}

void end_pm_thing(THREAD *t, int kind, ULONG_PTR h)
{
    /* What lies in a container or a notebook goes with it. */
    if (kind == T_CONTAINER) for (int k = T_RECORD; k <= T_NEWFIELD; k++) memset(t->things->live[k], 0, sizeof t->things->live[k]);
    if (kind == T_NOTEBOOK) memset(t->things->live[T_BOOKPAGE], 0, sizeof t->things->live[T_BOOKPAGE]);
    switch (is_control(kind) ? T_HWND : kind) {
    case T_HWND: case T_FRAME:
        /* Only its own thread ends a window. */
        if (!WinDestroyWindow((HWND)h) && WinIsWindow(t->hab, (HWND)h)) others_window((HWND)h);
        break;
    case T_DRAGINFO:
        DrgDeleteDraginfoStrHandles((PDRAGINFO)h);
        DrgFreeDraginfo((PDRAGINFO)h);
        break;
    case T_DRAGXFER: DrgFreeDragtransfer((PDRAGTRANSFER)h); break;
    case T_HELP: WinDestroyHelpInstance((HWND)h); break;
    case T_HPS: if (!WinReleasePS((HPS)h)) GpiDestroyPS((HPS)h); break;
    case T_HDC: DevCloseDC((HDC)h); break;
    case T_HBITMAP: GpiDeleteBitmap((HBITMAP)h); break;
    case T_HRGN: GpiDestroyRegion((HPS)thing(t, T_HPS), (HRGN)h); break;
    case T_HPAL: GpiDeletePalette((HPAL)h); break;
    case T_HPOINTER: WinDestroyPointer((HPOINTER)h); break;
    case T_HACCEL: WinDestroyAccelTable((HACCEL)h); break;
    case T_HMF: GpiDeleteMetaFile((HMF)h); break;
    case T_HINI: PrfCloseProfile((HINI)h); break;
    case T_HATOMTABLE: WinDestroyAtomTable((HATOMTBL)h); break;
    case T_HENUM: WinEndEnumWindows((HENUM)h); break;
    case T_HLIB: WinDeleteLibrary(t->hab, (HLIB)h); break;
    case T_HSTR: DrgDeleteStrHandle((HSTR)h); break;
    case T_HSWITCH: WinRemoveSwitchEntry((HSWITCH)h); break;
    case T_HPROGRAM: PrfRemoveProgram((HINI)thing(t, T_HINI), (HPROGRAM)h); break;
    case T_HSPL: SplQmClose((HSPL)h); break;
    default: break;
    }
}
