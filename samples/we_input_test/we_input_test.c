/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_input_test - the calls Warpine makes into a WE PM program that need
 * the pointer's or the keyboard's input, or a control painted (round
 * thirty-seven): each a System V call whose MPARAMs are 64 bits and whose
 * structures have 8-byte pointers. A GUI script (tests/integration.rs)
 *
 *   moves the pointer over the entry field      -> WM_CONTROLPOINTER;
 *   opens the menu, chooses its first item      -> WM_INITMENU,
 *       WM_MENUSELECT, WM_MENUEND, and an owner-drawn item's
 *       WM_MEASUREITEM / WM_DRAWITEM with its handle of 64 bits;
 *   drags from the client onto the container    -> CN_DRAGOVER, CN_DROP;
 *   drags the container's record off it         -> CN_INITDRAG;
 *   drags within the value set                  -> VN_INITDRAG,
 *       VN_DRAGOVER, VN_DROP;
 *   double clicks the record, then button 2     -> CN_ENTER,
 *       CN_CONTEXTMENU;
 *   drags the frame's sizing border             -> WM_QUERYTRACKINFO;
 *   closes the window                           -> the report.
 *
 * Without input: a dialog template's window of the program's own class
 * gets WM_CREATE; an owner-drawn slider, value set and notebook tab; MLN_OVERFLOW; a
 * circular slider's background colour; CM_PAINTBACKGROUND;
 * WM_ERASEBACKGROUND. The slider's, value set's and picture button's
 * control data, a menu's template and the drags' DRAGIMAGEs lie in the
 * reservation area (WRP_OBJ_AREA; anywhere where the host gives none).
 * Each check prints an ok / FAIL line, then "done N/M". */
#define INCL_WIN
#define INCL_DOS
#define INCL_GPI
#include <os2.h>
#include <string.h>
#include "we_input_test.h"

#define ID_CNR    1
#define ID_VS     2
#define ID_ENTRY  3
#define ID_SLIDER 4
#define ID_MLE    5
#define ID_DIAL   6
#define ID_PICT   7
#define ID_BOOK   8
#define IDM_INPUT 100
#define IDM_PLAIN 101
#define IDM_OWNER 102

#define ITEM_HANDLE ((MPARAM)0x1234567890ABCDEFULL)
#define AREA_SIZE   0x4000
#define MIN_CX      330
#define MIN_CY      260
#define KID_WORD    0x5A5A
#define RT_MENU_ID  3

static HAB  hab;
static HWND frame, client, cnr, vs, entry, slider, mle, dial, pict, book;
static ULONG page;
static int  passed, total;
static char *area;                      /* AREA_SIZE bytes past 4 GB */
static PRECORDCORE record;
static PSZ  RECORD_TEXT = (PSZ)"dropped.txt";

static void say(const char *s)
{
    ULONG n;
    DosWrite(1, (PVOID)s, strlen(s), &n);
}

/* A line in one DosWrite, as the runner reads it. */
static void check(const char *what, int ok)
{
    char line[200];
    total++;
    if (ok) passed++;
    strcpy(line, "we_input_test: ");
    strcat(line, what);
    strcat(line, ok ? ": ok\n" : ": FAIL\n");
    say(line);
}

/* ── What the session saw ───────────────────────────────────────────── */
static int kid_calls, kid_ok, kid_data_ok;
static int pointer_calls, pointer_ok;
static int init_calls, init_ok, select_calls, end_calls, end_ok, command_calls;
static int measure_calls, measure_ok, menu_draws, menu_draw_ok;
static int slider_draws, slider_ok, vs_draws, vs_ok;
static int book_draws, book_ok;
static int overflow_calls, overflow_ok, dial_calls, back_calls, back_ok, erase_calls, erase_ok;
static int over_calls, over_ok, drop_calls, drop_ok, initdrag_calls, initdrag_ok;
static int vinit_calls, vinit_ok, vover_ok, vdrop_calls, vdrop_ok;
static int enter_calls, enter_ok, context_calls, context_ok;
static int track_calls, track_ok;
static HWND first_result = (HWND)-1, second_result = (HWND)-1, third_result = (HWND)-1;

/* ── A dialog template's window of the program's class ──────────────── */
static MRESULT EXPENTRY kid_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_CREATE) {
        PCREATESTRUCT cs = (PCREATESTRUCT)PVOIDFROMMP(mp2);
        PUSHORT data = (PUSHORT)PVOIDFROMMP(mp1);
        kid_calls++;
        kid_ok = cs != NULL && cs->id == ID_KID && cs->pszText != NULL && strcmp((const char *)cs->pszText, "Kid") == 0
                 && cs->cx > 0 && cs->cy > 0 && cs->hwndParent == WinQueryWindow(hwnd, QW_PARENT)
                 && (cs->flStyle & WS_VISIBLE);
        kid_data_ok = data != NULL && cs != NULL && cs->pCtlData == (PVOID)data && data[2] == KID_WORD && data[3] == 0x1234;
        return 0;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

static MRESULT EXPENTRY dlg_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    return WinDefDlgProc(hwnd, msg, mp1, mp2);
}

/* ── Drags ──────────────────────────────────────────────────────────── */
static HWND drag(HWND source, PSZ name)
{
    PDRAGIMAGE img = (PDRAGIMAGE)(area + 0x100);
    DRAGITEM di;
    HWND target;
    PDRAGINFO pdi = DrgAllocDraginfo(1);
    memset(&di, 0, sizeof di);
    di.hwndItem = source;
    di.ulItemID = 1;
    di.hstrType = DrgAddStrHandle((PCSZ)"Plain Text");
    di.hstrRMF = DrgAddStrHandle((PCSZ)"<DRM_SHAREDMEM,DRF_TEXT>");
    di.hstrContainerName = DrgAddStrHandle((PCSZ)"C:\\");
    di.hstrSourceName = DrgAddStrHandle((PCSZ)name);
    di.hstrTargetName = DrgAddStrHandle((PCSZ)name);
    di.fsSupportedOps = DO_COPYABLE | DO_MOVEABLE;
    DrgSetDragitem(pdi, &di, sizeof di, 0);
    pdi->hwndSource = source;
    memset(img, 0, 2 * sizeof *img);
    img[0].cb = img[1].cb = sizeof *img;
    img[0].hImage = WinQuerySysPointer(HWND_DESKTOP, SPTR_FILE, FALSE);
    img[1].hImage = WinQuerySysPointer(HWND_DESKTOP, SPTR_ICONINFORMATION, FALSE);
    img[0].fl = img[1].fl = DRG_ICON;
    img[1].cxOffset = 16;
    target = DrgDrag(source, pdi, img, 2, VK_ENDDRAG, NULL);
    DrgDeleteDraginfoStrHandles(pdi);
    DrgFreeDraginfo(pdi);
    return target;
}

/* Whether `pdi` is a drag's DRAGINFO with one item named `name`. */
static int item_named(PDRAGINFO pdi, const char *name)
{
    char text[32] = "";
    PDRAGITEM item;
    if (pdi == NULL || !DrgAccessDraginfo(pdi)) return 0;
    item = DrgQueryDragitemPtr(pdi, 0);
    return item != NULL && DrgQueryStrName(item->hstrSourceName, sizeof text, (PSZ)text) && strcmp(text, name) == 0;
}

static void insert_record(void)
{
    RECORDINSERT ri;
    record = (PRECORDCORE)PVOIDFROMMR(WinSendMsg(cnr, CM_ALLOCRECORD, 0, MPFROMSHORT(1)));
    if (record == NULL) return;
    record->pszIcon = record->pszText = record->pszName = record->pszTree = RECORD_TEXT;
    memset(&ri, 0, sizeof ri);
    ri.cb = sizeof ri;
    ri.pRecordOrder = (PRECORDCORE)CMA_FIRST;
    ri.fInvalidateRecord = TRUE;
    ri.zOrder = CMA_TOP;
    ri.cRecordsInsert = 1;
    WinSendMsg(cnr, CM_INSERTRECORD, MPFROMP(record), MPFROMP(&ri));
}

/* ── What the controls ask and tell their owner ─────────────────────── */
static MRESULT container_control(ULONG code, MPARAM mp2)
{
    switch (code) {
    case CN_DRAGOVER: {
        PCNRDRAGINFO p = (PCNRDRAGINFO)PVOIDFROMMP(mp2);
        over_calls++;
        over_ok = p != NULL && p->pRecord == NULL && item_named(p->pDragInfo, "source.txt");
        return MRFROM2SHORT(DOR_DROP, DO_COPY);
    }
    case CN_DROP: {
        PCNRDRAGINFO p = (PCNRDRAGINFO)PVOIDFROMMP(mp2);
        drop_calls++;
        drop_ok = p != NULL && p->pRecord == NULL && item_named(p->pDragInfo, "source.txt");
        insert_record();
        return 0;
    }
    case CN_INITDRAG: {
        PCNRDRAGINIT p = (PCNRDRAGINIT)PVOIDFROMMP(mp2);
        initdrag_calls++;
        initdrag_ok = p != NULL && p->hwndCnr == cnr && record != NULL && p->pRecord == record && p->x > 0 && p->y > 0;
        second_result = drag(cnr, (PSZ)"record.txt");
        return 0;
    }
    case CN_ENTER: {
        PNOTIFYRECORDENTER p = (PNOTIFYRECORDENTER)PVOIDFROMMP(mp2);
        enter_calls++;
        enter_ok = p != NULL && record != NULL && p->hwndCnr == cnr && !p->fKey && p->pRecord == record;
        return 0;
    }
    case CN_CONTEXTMENU:
        context_calls++;
        context_ok = record != NULL && (PRECORDCORE)PVOIDFROMMP(mp2) == record;
        return 0;
    }
    return 0;
}

static MRESULT valueset_control(ULONG code, MPARAM mp2)
{
    PVSDRAGINFO p = (PVSDRAGINFO)PVOIDFROMMP(mp2);
    switch (code) {
    case VN_INITDRAG: {
        PVSDRAGINIT i = (PVSDRAGINIT)PVOIDFROMMP(mp2);
        vinit_calls++;
        vinit_ok = i != NULL && i->hwnd == vs && i->usRow == 1 && i->usColumn == 1;
        third_result = drag(vs, (PSZ)"value.txt");
        return 0;
    }
    case VN_DRAGOVER:
        if (p == NULL || p->usRow == 0) return MRFROM2SHORT(DOR_NODROP, 0);
        vover_ok = p->usRow == 1 && p->usColumn == 2 && item_named(p->pDragInfo, "value.txt");
        return MRFROM2SHORT(DOR_DROP, DO_COPY);
    case VN_DROP:
        vdrop_calls++;
        vdrop_ok = p != NULL && p->usRow == 1 && p->usColumn == 2 && item_named(p->pDragInfo, "value.txt");
        return 0;
    }
    return 0;
}

static MRESULT draw_item(ULONG id, POWNERITEM oi)
{
    if (id == ID_SLIDER) {
        slider_draws++;
        slider_ok = oi != NULL && oi->hwnd == slider && oi->hps != NULLHANDLE && oi->idItem >= SDA_RIBBONSTRIP
                    && oi->idItem <= SDA_SLIDERARM && oi->rclItem.xRight > oi->rclItem.xLeft;
        return (MRESULT)FALSE;
    }
    if (id == ID_VS) {
        if (oi != NULL && oi->idItem == VDA_ITEM) {
            vs_draws++;
            vs_ok = oi->hwnd == vs && oi->hps != NULLHANDLE && oi->rclItem.xRight > oi->rclItem.xLeft
                    && oi->rclItem.yTop > oi->rclItem.yBottom;
            WinFillRect(oi->hps, &oi->rclItem, CLR_DARKCYAN);
        }
        return (MRESULT)TRUE;
    }
    if (id == ID_BOOK) {
        book_draws++;
        book_ok = oi != NULL && oi->hwnd == book && oi->hps != NULLHANDLE && (ULONG)oi->hItem == page
                  && oi->rclItem.xRight > oi->rclItem.xLeft;
        return (MRESULT)FALSE;
    }
    if (oi != NULL && oi->idItem == IDM_OWNER) {
        menu_draws++;
        menu_draw_ok = oi->hps != NULLHANDLE && (MPARAM)oi->hItem == ITEM_HANDLE && oi->rclItem.xRight > oi->rclItem.xLeft;
        WinFillRect(oi->hps, &oi->rclItem, CLR_DARKGREEN);
        return (MRESULT)TRUE;
    }
    return (MRESULT)FALSE;
}

static void report(void);

static MRESULT EXPENTRY client_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    switch (msg) {
    case WM_PAINT: {
        RECTL r;
        HPS hps = WinBeginPaint(hwnd, NULLHANDLE, &r);
        WinQueryWindowRect(hwnd, &r);
        WinFillRect(hps, &r, CLR_PALEGRAY);
        WinEndPaint(hps);
        return 0;
    }
    case WM_ERASEBACKGROUND: {
        PRECTL r = (PRECTL)PVOIDFROMMP(mp2);
        erase_calls++;
        erase_ok = LONGFROMMP(mp1) != 0 && r != NULL && r->xRight > r->xLeft && r->yTop > r->yBottom;
        return (MRESULT)FALSE;
    }
    case WM_CONTROLPOINTER:
        if (SHORT1FROMMP(mp1) == ID_ENTRY) {
            pointer_calls++;
            pointer_ok = (HPOINTER)LONGFROMMP(mp2) == WinQuerySysPointer(HWND_DESKTOP, SPTR_TEXT, FALSE);
        }
        break;
    case WM_INITMENU:
        if (SHORT1FROMMP(mp1) == IDM_INPUT) {
            init_calls++;
            init_ok = WinIsWindow(hab, HWNDFROMMP(mp2));
        }
        return 0;
    case WM_MENUSELECT:
        if (SHORT1FROMMP(mp1) == IDM_PLAIN && SHORT2FROMMP(mp1) != 0) select_calls++;
        return (MRESULT)TRUE;
    case WM_MENUEND:
        if (SHORT1FROMMP(mp1) == (USHORT)FID_MENU) {
            end_calls++;
            end_ok = WinIsWindow(hab, HWNDFROMMP(mp2));
        }
        return 0;
    case WM_COMMAND:
        if (SHORT1FROMMP(mp1) == IDM_PLAIN) command_calls++;
        return 0;
    case WM_MEASUREITEM: {
        POWNERITEM oi = (POWNERITEM)PVOIDFROMMP(mp2);
        measure_calls++;
        measure_ok = oi != NULL && oi->idItem == IDM_OWNER;
        if (oi != NULL) { oi->rclItem.xRight = 150; oi->rclItem.yTop = 20; }
        return MRFROMSHORT(20);
    }
    case WM_DRAWITEM:
        return draw_item(SHORT1FROMMP(mp1), (POWNERITEM)PVOIDFROMMP(mp2));
    case WM_BEGINDRAG:
        first_result = drag(hwnd, (PSZ)"source.txt");
        return (MRESULT)TRUE;
    case DM_DRAGOVER:
        return MRFROM2SHORT(DOR_NEVERDROP, 0);
    case WM_CONTROL:
        switch (SHORT1FROMMP(mp1)) {
        case ID_CNR: return container_control(SHORT2FROMMP(mp1), mp2);
        case ID_VS: return valueset_control(SHORT2FROMMP(mp1), mp2);
        case ID_MLE:
            if (SHORT2FROMMP(mp1) == MLN_OVERFLOW) {
                POVERFLOW o = (POVERFLOW)PVOIDFROMMP(mp2);
                overflow_calls++;
                overflow_ok = o != NULL && (o->afErrInd & MLFETL_TEXTBYTES) && o->nBytesOver == 3;
            }
            return 0;
        case ID_DIAL:
            if (SHORT2FROMMP(mp1) == CSN_QUERYBACKGROUNDCOLOR) {
                dial_calls++;
                return (MRESULT)CLR_PALEGRAY;
            }
            return 0;
        }
        return 0;
    case WM_CLOSE:
        report();
        WinPostMsg(hwnd, WM_QUIT, 0, 0);
        return 0;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

/* The value set's subclass hands everything on: its owner is asked about
 * a drag as if there were none. */
static PFNWP old_vs;
static int vsub_drags;
static MRESULT EXPENTRY vs_sub(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == DM_DRAGOVER || msg == DM_DROP) vsub_drags++;
    return old_vs(hwnd, msg, mp1, mp2);
}

/* The container's subclass, asked to paint its background. */
static PFNWP old_cnr;
static MRESULT EXPENTRY cnr_sub(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == CM_PAINTBACKGROUND) {
        POWNERBACKGROUND ob = (POWNERBACKGROUND)PVOIDFROMMP(mp1);
        back_calls++;
        back_ok = ob != NULL && ob->hwnd == hwnd && ob->hps != NULLHANDLE && ob->idWindow == ID_CNR
                  && ob->rclBackground.xRight > ob->rclBackground.xLeft;
        if (ob != NULL) WinFillRect(ob->hps, &ob->rclBackground, CLR_WHITE);
        return (MRESULT)TRUE;
    }
    return old_cnr(hwnd, msg, mp1, mp2);
}

/* The frame's subclass, asked for its sizing's limits. */
static PFNWP old_frame;
static MRESULT EXPENTRY frame_sub(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    MRESULT r = old_frame(hwnd, msg, mp1, mp2);
    if (msg == WM_QUERYTRACKINFO) {
        PTRACKINFO ti = (PTRACKINFO)PVOIDFROMMP(mp2);
        track_calls++;
        track_ok = ti != NULL && ti->rclTrack.xRight > ti->rclTrack.xLeft && ti->rclTrack.yTop > ti->rclTrack.yBottom;
        if (ti != NULL) { ti->ptlMinTrackSize.x = MIN_CX; ti->ptlMinTrackSize.y = MIN_CY; }
    }
    return r;
}

static void report(void)
{
    SWP pos;
    check("WM_CONTROLPOINTER with the entry field's I-beam", pointer_calls >= 1 && pointer_ok);
    check("WM_INITMENU with the pull-down", init_calls >= 1 && init_ok);
    check("WM_MENUSELECT for the item chosen, its WM_COMMAND after it", select_calls == 1 && command_calls == 1);
    check("WM_MENUEND with the menu bar", end_calls >= 1 && end_ok);
    {
        /* Its picture's middle is not its face's colour. */
        POINTL middle = { 20, 20 }, face = { 5, 5 };
        HPS hps = WinGetPS(pict);
        LONG a = GpiQueryPel(hps, &middle), b = GpiQueryPel(hps, &face);
        WinReleasePS(hps);
        check("a picture button's BTNCDATA in the area: its picture drawn", pict != NULLHANDLE && a >= 0 && b >= 0 && a != b);
    }
    check("WM_MEASUREITEM for an owner-drawn menu item", measure_calls >= 1 && measure_ok);
    check("WM_DRAWITEM for an owner-drawn menu item, its handle of 64 bits whole", menu_draws >= 1 && menu_draw_ok);
    check("WM_DRAWITEM for an owner-drawn slider's parts", slider_draws >= 1 && slider_ok);
    check("WM_DRAWITEM for a value set's item", vs_draws >= 1 && vs_ok);
    check("WM_DRAWITEM for a notebook's tab", book_draws >= 1 && book_ok);
    check("MLN_OVERFLOW with its MLEOVERFLOW", overflow_calls >= 1 && overflow_ok);
    check("CSN_QUERYBACKGROUNDCOLOR from a circular slider", dial_calls >= 1);
    check("CM_PAINTBACKGROUND with its OWNERBACKGROUND", back_calls >= 1 && back_ok);
    check("WM_ERASEBACKGROUND with a presentation space and a RECTL", erase_calls >= 1 && erase_ok);
    check("CN_DRAGOVER with its CNRDRAGINFO", over_calls >= 1 && over_ok);
    check("CN_DROP with its CNRDRAGINFO", drop_calls == 1 && drop_ok);
    check("... DrgDrag, its DRAGIMAGEs in the area, returns the container", first_result == cnr);
    check("CN_INITDRAG with its CNRDRAGINIT, the record whole", initdrag_calls == 1 && initdrag_ok);
    check("... the drag the client refuses returns NULLHANDLE", second_result == NULLHANDLE);
    check("VN_INITDRAG with its VSDRAGINIT", vinit_calls == 1 && vinit_ok);
    check("VN_DRAGOVER with its VSDRAGINFO", vover_ok);
    check("VN_DROP with its VSDRAGINFO", vdrop_calls == 1 && vdrop_ok && third_result == vs);
    check("a subclassed value set hands the drag on", vsub_drags >= 2);
    check("CN_ENTER from a double click, its record", enter_calls == 1 && enter_ok);
    check("CN_CONTEXTMENU with the record in mp2", context_calls == 1 && context_ok);
    check("WM_QUERYTRACKINFO with its TRACKINFO", track_calls >= 1 && track_ok);
    check("... whose limits, as the program set them, hold the drag",
          WinQueryWindowPos(frame, &pos) && pos.cx == MIN_CX && pos.cy == MIN_CY);
}

static void make_menu(void)
{
    HWND bar = WinCreateWindow(frame, WC_MENU, (PCSZ)"", MS_ACTIONBAR, 0, 0, 0, 0, frame, HWND_TOP, FID_MENU, NULL, NULL);
    HWND pull = WinCreateWindow(HWND_OBJECT, WC_MENU, (PCSZ)"", 0, 0, 0, 0, 0, frame, HWND_TOP, IDM_INPUT, NULL, NULL);
    MENUITEM mi;
    memset(&mi, 0, sizeof mi);
    mi.iPosition = MIT_END;
    mi.afStyle = MIS_TEXT;
    mi.id = IDM_PLAIN;
    WinSendMsg(pull, MM_INSERTITEM, MPFROMP(&mi), MPFROMP("~Plain"));
    mi.afStyle = MIS_OWNERDRAW;
    mi.id = IDM_OWNER;
    WinSendMsg(pull, MM_INSERTITEM, MPFROMP(&mi), MPFROMP(""));
    WinSendMsg(pull, MM_SETITEMHANDLE, MPFROMSHORT(IDM_OWNER), ITEM_HANDLE);
    mi.afStyle = MIS_TEXT | MIS_SUBMENU;
    mi.id = IDM_INPUT;
    mi.hwndSubMenu = pull;
    WinSendMsg(bar, MM_INSERTITEM, MPFROMP(&mi), MPFROMP("~Input"));
    WinSendMsg(frame, WM_UPDATEFRAME, MPFROMLONG(FCF_MENU), 0);
}

/* The controls whose creation data lies in the area. */
static void area_controls(void)
{
    PSLDCDATA sd = (PSLDCDATA)(area + 0x200);
    PVSCDATA vd = (PVSCDATA)(area + 0x240);
    PBTNCDATA bd = (PBTNCDATA)(area + 0x280);
    PVOID res = NULL;
    ULONG size = 0;
    HWND menu = NULLHANDLE;

    sd->cbSize = sizeof *sd;
    sd->usScale1Increments = 7;
    sd->usScale1Spacing = 20;
    slider = WinCreateWindow(client, WC_SLIDER, (PCSZ)"", WS_VISIBLE | SLS_HORIZONTAL | SLS_OWNERDRAW, 10, 58, 170, 30,
                             client, HWND_TOP, ID_SLIDER, sd, NULL);
    check("a slider's SLDCDATA in the area",
          slider != NULLHANDLE
          && SHORT2FROMMR(WinSendMsg(slider, SLM_QUERYSLIDERINFO, MPFROM2SHORT(SMA_SLIDERARMPOSITION, SMA_RANGEVALUE), 0)) == 120);

    vd->cbSize = sizeof *vd;
    vd->usRowCount = 1;
    vd->usColumnCount = 2;
    vs = WinCreateWindow(client, WC_VALUESET, (PCSZ)"", WS_VISIBLE | VS_RGB | VS_BORDER, 10, 150, 170, 60,
                         client, HWND_TOP, ID_VS, vd, NULL);
    old_vs = WinSubclassWindow(vs, vs_sub);
    WinSendMsg(vs, VM_SETITEM, MPFROM2SHORT(1, 1), MPFROMLONG(0x00C00000));
    check("a value set's VSCDATA in the area",
          vs != NULLHANDLE && LONGFROMMR(WinSendMsg(vs, VM_SETITEM, MPFROM2SHORT(1, 2), MPFROMLONG(0x000000C0)))
          && !LONGFROMMR(WinSendMsg(vs, VM_SETITEM, MPFROM2SHORT(1, 3), 0)));
    WinSendMsg(vs, VM_SETITEMATTR, MPFROM2SHORT(1, 1), MPFROM2SHORT(VIA_DRAGGABLE, TRUE));
    WinSendMsg(vs, VM_SETITEMATTR, MPFROM2SHORT(1, 2), MPFROM2SHORT(VIA_DROPONABLE, TRUE));
    WinSendMsg(vs, VM_SETITEMATTR, MPFROM2SHORT(1, 2), MPFROM2SHORT(VIA_OWNERDRAW, TRUE));

    bd->cb = sizeof *bd;
    bd->hImage = WinQuerySysPointer(HWND_DESKTOP, SPTR_ICONINFORMATION, FALSE);
    pict = WinCreateWindow(client, WC_BUTTON, (PCSZ)"", WS_VISIBLE | BS_PUSHBUTTON | BS_ICON, 140, 8, 40, 40,
                           client, HWND_TOP, ID_PICT, bd, NULL);
    if (DosGetResource(0, RT_MENU_ID, ID_TMPL, &res) == NO_ERROR
        && DosQueryResourceSize(0, RT_MENU_ID, ID_TMPL, &size) == NO_ERROR && size < AREA_SIZE - 0x1000) {
        memcpy(area + 0x1000, res, size);
        menu = WinCreateMenu(HWND_OBJECT, area + 0x1000);
    }
    {
        MENUITEM mi;
        check("a menu's template in the area",
              menu != NULLHANDLE && WinSendMsg(menu, MM_QUERYITEM, MPFROM2SHORT(IDM_ITEM, TRUE), MPFROMP(&mi)) && mi.id == IDM_ITEM);
    }
    if (menu != NULLHANDLE) WinDestroyWindow(menu);
}

static void set_up(void)
{
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER;
    PVOID p = NULL;
    CNRINFO ci;
    HWND dlg;

    if (DosAllocMem(&p, AREA_SIZE, PAG_COMMIT | PAG_READ | PAG_WRITE | WRP_OBJ_AREA) != NO_ERROR)
        DosAllocMem(&p, AREA_SIZE, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_ANY);
    area = (char *)p;
    check("memory past 4 GB", (ULONG_PTR)area > 0xFFFFFFFFUL);

    WinRegisterClass(hab, (PCSZ)"InputKid", kid_proc, 0, 0);
    dlg = WinLoadDlg(HWND_DESKTOP, NULLHANDLE, dlg_proc, 0, ID_DLG, NULL);
    check("WM_CREATE for a dialog item of the program's class, its 64-bit CREATESTRUCT",
          dlg != NULLHANDLE && kid_calls == 1 && kid_ok);
    check("... and its control data in mp1 and pCtlData", kid_data_ok);
    WinDestroyWindow(dlg);

    WinRegisterClass(hab, (PCSZ)"InputTest", client_proc, CS_SIZEREDRAW, 0);
    frame = WinCreateStdWindow(HWND_DESKTOP, 0, &flags, (PCSZ)"InputTest", (PCSZ)"Calls that need input", 0, NULLHANDLE, 0,
                               &client);
    make_menu();
    old_frame = WinSubclassWindow(frame, frame_sub);
    cnr = WinCreateWindow(client, WC_CONTAINER, (PCSZ)"", WS_VISIBLE, 200, 8, 190, 220, client, HWND_TOP, ID_CNR, NULL, NULL);
    old_cnr = WinSubclassWindow(cnr, cnr_sub);
    memset(&ci, 0, sizeof ci);
    ci.cb = sizeof ci;
    ci.flWindowAttr = CV_TEXT | CA_OWNERPAINTBACKGROUND;
    WinSendMsg(cnr, CM_SETCNRINFO, MPFROMP(&ci), MPFROMLONG(CMA_FLWINDOWATTR));
    area_controls();
    entry = WinCreateWindow(client, WC_ENTRYFIELD, (PCSZ)"text", WS_VISIBLE | ES_MARGIN, 10, 122, 120, 20, client, HWND_TOP,
                            ID_ENTRY, NULL, NULL);
    mle = WinCreateWindow(client, WC_MLE, (PCSZ)"", WS_VISIBLE | MLS_BORDER, 10, 8, 60, 40, client, HWND_TOP, ID_MLE, NULL, NULL);
    WinRegisterCircularSlider();
    dial = WinCreateWindow(client, WC_CIRCULARSLIDER, (PCSZ)"", WS_VISIBLE, 78, 4, 54, 50, client, HWND_TOP, ID_DIAL, NULL, NULL);
    /* A page with nothing on its tab: the owner's to draw. */
    book = WinCreateWindow(client, WC_NOTEBOOK, (PCSZ)"", WS_VISIBLE | BKS_TABBEDDIALOG | BKS_MAJORTABTOP, 100, 90, 90, 30,
                           client, HWND_TOP, ID_BOOK, NULL, NULL);
    page = LONGFROMMR(WinSendMsg(book, BKM_INSERTPAGE, NULL, MPFROM2SHORT(BKA_MAJOR, BKA_FIRST)));
    /* Six characters deleted, the limit then three, the deletion undone. */
    WinSendMsg(mle, MLM_INSERT, MPFROMP("sixsix"), 0);
    WinSendMsg(mle, MLM_DELETE, MPFROMLONG(0), MPFROMLONG(6));
    WinSendMsg(mle, MLM_SETTEXTLIMIT, MPFROMLONG(3), 0);
    WinSendMsg(mle, MLM_UNDO, 0, 0);
    WinSetWindowPos(frame, HWND_TOP, 100, 200, 400, 300, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE);
    WinInvalidateRect(frame, NULL, TRUE);
}

int main(void)
{
    HMQ hmq;
    QMSG q;
    hab = WinInitialize(0);
    hmq = WinCreateMsgQueue(hab, 0);
    set_up();
    while (WinGetMsg(hab, &q, NULLHANDLE, 0, 0)) WinDispatchMsg(hab, &q);
    WinDestroyWindow(frame);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    {
        char line[48] = "we_input_test: done ";
        char *p = line + strlen(line);
        *p++ = (char)('0' + passed / 10); *p++ = (char)('0' + passed % 10); *p++ = '/';
        *p++ = (char)('0' + total / 10); *p++ = (char)('0' + total % 10); *p++ = '\n'; *p = 0;
        say(line);
    }
    return passed == total ? 0 : 1;
}
