/* SPDX-License-Identifier: GPL-3.0-or-later
 * im_test.c - a program that takes part in what is typed with an input
 * method (ADR-0215 stage 4), by the calls of <os2im.h>. One source, built as
 * a 32-bit and as a WE program (GCC or clang, the SDK).
 *
 * First the calls themselves, in ok / FAIL lines ("im_test: done n/n"); with
 * the argument /NONE they are made where there is no input method. Then
 * three windows, one above the other, the tests type into:
 *   placed  says where and in which font the text is composed and where the
 *           candidates go, and leaves the rest to WinDefWindowProc
 *   own     shows the text and the candidates itself and takes the result by
 *           ImGetResultString; it has no text cursor
 *   none    has no input method (ImAssociateInstance with NULLHANDLE)
 * In `own`, "x" composed is given up at once and "z" typed as it is
 * (ImRequestIME), and of a word with three candidates the second is taken.
 * F2 there switches the input method of its instance (ImSetIMMode).
 *
 * With the argument /TYPE none of these calls is made: the program only says
 * what each window takes (WrpSetWindowInputType): `placed` nothing, `own`
 * text, `none` single keys, for which the user switches the engine on.
 *
 * When it closes it writes what each window got ("im_test: own [...]") and
 * what `own` was told, in order ("im_test: told [...]").
 *
 * Desktop coordinates (from the top left): the windows' middles at x 240,
 * y 208 (placed), 328 (own) and 448 (none).
 */
#define INCL_WIN
#define INCL_GPI
#define INCL_DOS
#define INCL_ERRORS
#include <os2.h>
#include <os2im.h>
#include <stdio.h>
#include <string.h>

enum { TEXT = 200, TOLD = 2000, LIST = 2048, CP_UTF_8 = 1208 };
/* Window words' numbers, by the windows' ids. */
enum { PLACED = 1, OWN, NONE, WINDOWS };

static HAB hab;
static HWND win[WINDOWS];
static char typed[WINDOWS][TEXT], told[TOLD];
/* What `own` shows: the text, its selected bytes, the candidates. */
static char composed[TEXT], attr[TEXT];
static ULONG composed_len;
static union { CANDIDATELISTHEADER head; char room[LIST]; } list;
static HIMI own_himi;
static int good, bad;

static void check(int ok, const char *what)
{
    printf("%s  %s\n", ok ? "ok" : "FAIL", what);
    if (ok) good++; else bad++;
}

static void tell(const char *what)
{
    size_t n = strlen(told);
    snprintf(told + n, sizeof told - n, "%s%s", n ? " " : "", what);
}

static void add(int which, const char *text)
{
    size_t n = strlen(typed[which]);
    snprintf(typed[which] + n, TEXT - n, "%s", text);
}

/* The conversion changed: get it, and show it. */
static void conversion(HWND hwnd)
{
    ULONG clause[16], cursor = 99, n = sizeof cursor, clauses = sizeof clause, attrs = sizeof attr;
    char line[TEXT + 80];

    composed_len = sizeof composed;
    if (ImGetConversionString(own_himi, IMR_CONV_CONVERSIONSTRING, composed, &composed_len)) composed[0] = 0;
    if (ImGetConversionString(own_himi, IMR_CONV_CONVERSIONATTR, attr, &attrs)
        || ImGetConversionString(own_himi, IMR_CONV_CONVERSIONCLAUSE, clause, &clauses)
        || ImGetConversionString(own_himi, IMR_CONV_CURSORPOS, &cursor, &n)) tell("error");
    snprintf(line, sizeof line, "%s/%lu/%lu@%lu", composed, (unsigned long)attrs, (unsigned long)(clauses / 4 - 1), (unsigned long)cursor);
    tell(line);
    if (!strcmp(composed, "x")) ImRequestIME(own_himi, REQ_CONVERSIONSTRING, CNV_CANCEL, 0);
    if (!strcmp(composed, "z")) ImRequestIME(own_himi, REQ_CONVERSIONSTRING, CNV_COMPLETE, 0);
    WinInvalidateRect(hwnd, NULL, FALSE);
}

static void candidates(HWND hwnd, ULONG what)
{
    ULONG n = sizeof list;
    char line[40];

    if (what & IMR_CANDIDATE_HIDE) {
        list.head.ulCount = 0;
        tell("hide");
    } else if (ImQueryCandidateList(own_himi, 0, &list.head, &n)) {
        tell("error");
    } else {
        snprintf(line, sizeof line, "%lu:%lu", (unsigned long)list.head.ulCount, (unsigned long)list.head.ulSelection);
        tell(line);
        if (list.head.ulCount == 3) ImRequestIME(own_himi, REQ_SELECTCANDIDATE, 0, 1);
    }
    WinInvalidateRect(hwnd, NULL, FALSE);
}

static MRESULT own_request(HWND hwnd, MPARAM mp1, MPARAM mp2)
{
    ULONG what = LONGFROMMP(mp2);
    switch (LONGFROMMP(mp1)) {
    case IMR_CONVRESULT:
        if (what & IMR_RESULT_RESULTSTRING) {
            char text[TEXT];
            ULONG n = sizeof text;
            if (!ImGetResultString(own_himi, IMR_RESULT_RESULTSTRING, text, &n)) add(OWN, text);
            tell("result");
        }
        if (what & IMR_CONV_CONVERSIONSTRING) conversion(hwnd);
        return (MRESULT)TRUE;
    case IMR_CANDIDATE:
        candidates(hwnd, what);
        return (MRESULT)TRUE;
    case IMR_INSTANCEACTIVATE:
        tell(what >> 16 ? "active" : "inactive");
        break;
    case IMR_STATUS:
        if (what & IMR_STATUS_INPUTMODE) tell("mode");
        break;
    }
    return WinDefWindowProc(hwnd, WM_IMEREQUEST, mp1, mp2);
}

static void text_at(HPS hps, LONG x, LONG y, LONG colour, const char *s, size_t n)
{
    POINTL at = { x, y };
    GpiSetColor(hps, colour);
    GpiCharStringAt(hps, &at, (LONG)n, (PCH)s);
}

static void paint(HWND hwnd, int which)
{
    RECTL rc;
    HPS hps = WinBeginPaint(hwnd, NULLHANDLE, NULL);
    WinQueryWindowRect(hwnd, &rc);
    WinFillRect(hps, &rc, CLR_WHITE);
    GpiCreateLogColorTable(hps, 0, LCOLF_RGB, 0, 0, NULL);
    GpiSetCp(hps, CP_UTF_8);
    text_at(hps, 6, rc.yTop - 20, 0, typed[which], strlen(typed[which]));
    if (which == OWN) {
        ULONG i, marked = memchr(attr, CP_ATTR_TARGET_CONVERTED, sizeof attr) != NULL;
        text_at(hps, 6, 40, marked ? 0xC00000 : 0x0000C0, composed, strlen(composed));
        for (i = 0; i < list.head.ulCount; i++) {
            const char *s = list.room + list.head.aulOffset[i];
            text_at(hps, 6 + 28 * (LONG)i, 8, i == list.head.ulSelection ? 0xC00000 : 0, s, strlen(s));
        }
    }
    WinEndPaint(hps);
}

static void key(int which, MPARAM mp1, MPARAM mp2)
{
    USHORT fs = SHORT1FROMMP(mp1), vk = SHORT2FROMMP(mp2);
    char c[2] = { (char)SHORT1FROMMP(mp2), 0 };
    if (fs & KC_KEYUP) return;
    if ((fs & KC_VIRTUALKEY) && vk == VK_F2 && which == OWN) {
        ULONG input, conv;
        if (!ImQueryIMMode(own_himi, &input, &conv)) ImSetIMMode(own_himi, input ^ IMI_IM_IME_ON, conv);
    } else if ((fs & KC_CHAR) && (unsigned char)c[0] >= ' ') {
        add(which, c);
        WinInvalidateRect(win[which], NULL, FALSE);
    }
}

static MRESULT EXPENTRY text_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    int which = WinQueryWindowUShort(hwnd, QWS_ID);
    switch (msg) {
    case WM_BUTTON1DOWN:
        WinSetFocus(HWND_DESKTOP, hwnd);
        return (MRESULT)TRUE;
    case WM_SETFOCUS:
        if (which == PLACED) {
            if (SHORT1FROMMP(mp2)) {
                WinCreateCursor(hwnd, 6, 60, 2, 16, CURSOR_SOLID, NULL);
                WinShowCursor(hwnd, TRUE);
            } else {
                WinDestroyCursor(hwnd);
            }
        }
        return 0;
    case WM_CHAR:
        key(which, mp1, mp2);
        return (MRESULT)TRUE;
    case WM_IMEREQUEST:
        if (which == OWN) return own_request(hwnd, mp1, mp2);
        break;
    case WM_IMENOTIFY:
        if (which == OWN) tell(LONGFROMMP(mp1) == IMN_STARTCONVERSION ? "start" : LONGFROMMP(mp1) == IMN_ENDCONVERSION ? "end" : "?");
        break;
    case WM_PAINT:
        paint(hwnd, which);
        return 0;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

static MRESULT EXPENTRY client_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_PAINT) {
        RECTL rc;
        HPS hps = WinBeginPaint(hwnd, NULLHANDLE, &rc);
        WinFillRect(hps, &rc, CLR_PALEGRAY);
        WinEndPaint(hps);
        return 0;
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

/* What each window takes, without any input method call. */
static void types(HWND frame)
{
    check(!WrpSetWindowInputType(win[PLACED], WRP_INPUT_NONE) && !WrpSetWindowInputType(win[OWN], WRP_INPUT_TEXT)
          && !WrpSetWindowInputType(win[NONE], WRP_INPUT_KEYS), "WrpSetWindowInputType");
    check(!WrpSetWindowInputType(frame, WRP_INPUT_PASSWORD) && !WrpSetWindowInputType(frame, WRP_INPUT_DEFAULT), "and back");
    check(!WrpSetWindowInputType(frame, WRP_INPUT_ADDRESS) && !WrpSetWindowInputType(frame, WRP_INPUT_DEFAULT), "an address, and back");
    check(WrpSetWindowInputType(win[OWN], 77) == ERROR_INVALID_PARAMETER && WrpSetWindowInputType(0x7FFFFFF0, WRP_INPUT_TEXT) == ERROR_INVALID_HANDLE, "its errors");
}

/* The calls by themselves, `there` an input method to use. */
static void calls(HMQ hmq, HWND frame, HWND client, int there)
{
    HIMI himi = 0, again = 0, made = 0, prev = 0;
    HWND im = 0, im2 = 0;
    ULONG n, id = 9, input = 0, conv = 0, flag = 9;
    IMMODE mode = { 9, 9 };
    CONVERSIONPOS where = { CPS_POINT, { 5, 6 }, { 0, 0, 0, 0 } }, there_now;
    CANDIDATEPOS beside = { 0, CPS_EXCLUDE, { 0, 0 }, { 1, 2, 3, 4 } }, beside_now;
    GRADIENTL up = { 0, 1 }, along = { 0, 0 };
    POINTL pt = { 3, 4 }, pt2 = { 0, 0 };
    SIZEL size = { 9, 9 };
    FATTRS font;
    union { IMEINFOHEADER head; char room[256]; } info;
    char text[16];
    BOOL is = 9;

    check(!ImGetInstance(client, &himi) && himi, "a window has an instance");
    check(!ImGetInstance(win[OWN], &again) && again == himi && !ImGetInstance(frame, &again) && again == himi, "its frame's");
    check(!ImReleaseInstance(client, himi), "ImReleaseInstance");
    check(ImGetInstance(0x7FFFFFF0, &again) == ERROR_INVALID_HANDLE && ImReleaseInstance(client, 0x7FFFFFF0) == ERROR_INVALID_HANDLE, "handles of nothing are refused");
    check(ImDestroyInstance(himi) != 0, "a window's own instance is not destroyed");
    check(!ImCreateInstance(&made) && made && made != himi, "ImCreateInstance");
    check(!ImAssociateInstance(client, made, &prev) && prev == himi && !ImGetInstance(client, &again) && again == made, "ImAssociateInstance");
    check(!ImDestroyInstance(made) && !ImGetInstance(client, &again) && again == himi, "destroyed, the window has its default one");
    check(ImSetIMMode(made, 0, 0) == ERROR_INVALID_HANDLE, "an instance destroyed is no more");

    check(!ImQueryMsgQueueProperty(hmq, &flag) && flag == MQP_INSTANCE_PERFRAME, "an instance per frame");
    check(!ImSetMsgQueueProperty(hmq, MQP_INSTANCE_PERMQ) && !ImGetInstance(frame, &again) && again && again != himi
          && !ImSetMsgQueueProperty(hmq, MQP_INSTANCE_PERFRAME) && !ImGetInstance(frame, &again) && again == himi, "or one per queue");
    check(ImSetMsgQueueProperty(hmq, 7) == ERROR_INVALID_PARAMETER, "another property is refused");

    check(!ImQueryDefaultIME(CP_UTF_8, &id) && (id != 0) == there, "ImQueryDefaultIME");
    n = 1;
    check(!ImQueryIMEList(CP_UTF_8, &id, &n) && n == (ULONG)there, "ImQueryIMEList");
    check(!ImQueryCurrentIME(himi, &id) && (id != 0) == there, "ImQueryCurrentIME");
    if (there) {
        ULONG named = 0;
        n = sizeof info;
        check(!ImQueryIMEInfo(id, &info.head, &n) && n == info.head.cbSize && strlen(info.room + info.head.offsetDescription) == info.head.ulDescriptionLen, "ImQueryIMEInfo");
        check(!ImQueryIMEID((PSZ)info.head.szIMEName, &named) && named == id, "ImQueryIMEID");
        n = 4;
        check(ImQueryIMEInfo(id, &info.head, &n) == ERROR_BUFFER_OVERFLOW && n > 4, "a buffer too small");
        check(!ImQueryIMMode(himi, &input, &conv) && (input & IMI_IM_IME_ON), "on");
        check(!ImSetCurrentIME(himi, SCI_NOIME, 0) && !ImQueryIMMode(himi, &input, &conv) && !(input & IMI_IM_IME_ON)
              && !ImSetCurrentIME(himi, SCI_SETBYID, id) && !ImQueryIMMode(himi, &input, &conv) && (input & IMI_IM_IME_ON), "ImSetCurrentIME");
    } else {
        check(!ImQueryIMMode(himi, &input, &conv) && !(input & IMI_IM_IME_ON), "off");
        check(ImSetCurrentIME(himi, SCI_NEXT, 0) == ERROR_INVALID_PARAMETER && ImRequestIME(himi, REQ_CONVERSIONSTRING, CNV_CANCEL, 0) == ERROR_NOT_SUPPORTED, "nothing to choose or ask");
    }
    check(!ImSetIMMode(himi, input | IMI_IM_NLS_KATAKANA, IMI_CM_SINGLE) && !ImQueryIMMode(himi, &id, &conv) && id == (input | IMI_IM_NLS_KATAKANA) && conv == IMI_CM_SINGLE, "the modes are kept");

    check(!ImSetConversionWindowPos(himi, &where) && !ImQueryConversionWindowPos(himi, &there_now) && !memcmp(&where, &there_now, sizeof where), "the conversion's place");
    where.ulStyle = 0x40;
    check(ImSetConversionWindowPos(himi, &where) == ERROR_INVALID_PARAMETER, "of a style there is");
    where.ulStyle = CPS_DEFAULT;
    ImSetConversionWindowPos(himi, &where);
    check(!ImSetCandidateWindowPos(himi, &beside) && !ImQueryCandidateWindowPos(himi, &beside_now) && !memcmp(&beside, &beside_now, sizeof beside), "the candidates' place");
    beside.ulIndex = 1;
    check(ImSetCandidateWindowPos(himi, &beside) == ERROR_INVALID_PARAMETER, "of the one list");
    check(!ImQueryConversionFont(himi, &font) && font.usRecordLength == sizeof font && !ImSetConversionFont(himi, &font), "the conversion's font");
    check(ImSetConversionAngle(himi, &up) == ERROR_NOT_SUPPORTED && !ImQueryConversionAngle(himi, &along) && along.x == 1 && along.y == 0, "along the x axis only");
    check(!ImSetStatusWindowPos(himi, &pt) && !ImQueryStatusWindowPos(himi, &pt2, &size) && pt2.x == 3 && pt2.y == 4 && !size.cx, "the status window's place");
    n = sizeof text;
    check(!ImGetConversionString(himi, IMR_CONV_CONVERSIONSTRING, text, &n) && n == 1 && !text[0], "nothing is composed");
    n = 0;
    check(!ImGetConversionString(himi, IMR_CONV_CURSORPOS, NULL, &n) && n == 4, "the size asked for");
    check(ImGetResultString(himi, IMR_CONV_CURSORPOS, text, &n) == ERROR_INVALID_PARAMETER, "another call's index");
    n = 9;
    check(!ImQueryCandidateList(himi, IM_CANDIDATELISTS, NULL, &n) && n == 0, "no candidates");
    check(ImEscape(himi, 1, NULL) == ERROR_NOT_SUPPORTED && ImShowIMEDlg(himi, IME_DLG_CONFIG, NULL) == ERROR_NOT_SUPPORTED, "what no engine offers");

    check(!ImQueryDefaultIMWindow(client, &im) && im && !ImQueryDefaultIMWindow(win[OWN], &im2) && im2 == im, "one IM window");
    check(WinIsWindow(hab, im) && !WinSendMsg(im, WM_IMECONTROL, MPFROMLONG(99), 0) == 0, "that refuses what it does not know");
    WinSetFocus(HWND_DESKTOP, client);
    check(!WinSendMsg(im, WM_IMECONTROL, MPFROMLONG(IMC_QUERYIMMODE), MPFROMP(&mode)) && mode.ulConversionMode == IMI_CM_SINGLE, "WM_IMECONTROL");
    check(!ImIsIMEMessage(im, WM_IMENOTIFY, MPFROMLONG(IMN_STARTCONVERSION), 0, &is) && is == TRUE
          && !ImIsIMEMessage(im, WM_CHAR, 0, 0, &is) && is == FALSE, "ImIsIMEMessage");
    ImSetIMMode(himi, input, 0);
}

int main(int argc, char *argv[])
{
    static const char *const names[WINDOWS] = { "", "placed", "own", "none" };
    int there = argc < 2 || strcmp(argv[1], "/NONE"), only_types = argc > 1 && !strcmp(argv[1], "/TYPE"), i;
    HMQ hmq;
    QMSG qmsg;
    HIMI himi, prev;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU;
    HWND frame, client;
    CONVERSIONPOS where = { CPS_POINT, { 60, 30 }, { 0, 0, 0, 0 } };
    CANDIDATEPOS beside = { 0, CPS_EXCLUDE, { 0, 0 }, { 200, 0, 260, 60 } };
    FATTRS font;

    setvbuf(stdout, NULL, _IONBF, 0);
    hab = WinInitialize(0);
    hmq = WinCreateMsgQueue(hab, 0);
    WinSetCp(hmq, CP_UTF_8);
    WinRegisterClass(hab, (PCSZ)"ImClient", client_proc, CS_SIZEREDRAW, 0);
    WinRegisterClass(hab, (PCSZ)"ImText", text_proc, 0, 0);
    frame = WinCreateStdWindow(HWND_DESKTOP, 0, &flags, (PCSZ)"ImClient", (PCSZ)"Input method calls", 0, NULLHANDLE, 0, &client);
    WinSetWindowPos(frame, HWND_TOP, 40, 260, 400, 400, SWP_MOVE | SWP_SIZE | SWP_SHOW | SWP_ACTIVATE);
    for (i = PLACED; i < WINDOWS; i++)
        win[i] = WinCreateWindow(client, (PCSZ)"ImText", (PCSZ)"", WS_VISIBLE, 20, 370 - 120 * i + (i == NONE ? 20 : 0), 360, i == NONE ? 60 : 100, client, HWND_TOP, i, NULL, NULL);
    if (only_types) {
        types(frame);
    } else {
        calls(hmq, frame, client, there);
        /* Each window an instance of its own. */
        ImCreateInstance(&himi);
        ImSetConversionWindowPos(himi, &where);
        ImSetCandidateWindowPos(himi, &beside);
        ImQueryConversionFont(himi, &font);
        strcpy(font.szFacename, "IBM Plex Mono");
        font.lMaxBaselineExt = 24;
        ImSetConversionFont(himi, &font);
        ImAssociateInstance(win[PLACED], himi, &prev);
        ImCreateInstance(&own_himi);
        ImAssociateInstance(win[OWN], own_himi, &prev);
        check(!ImAssociateInstance(win[NONE], NULLHANDLE, &prev) && prev && !ImGetInstance(win[NONE], &himi) && !himi, "a window without an input method");
    }
    printf("im_test: done %d/%d\n", good, good + bad);

    while (WinGetMsg(hab, &qmsg, NULLHANDLE, 0, 0)) WinDispatchMsg(hab, &qmsg);
    for (i = PLACED; i < WINDOWS; i++) printf("im_test: %s [%s]\n", names[i], typed[i]);
    printf("im_test: told [%s]\n", told);

    WinDestroyWindow(frame);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    return bad != 0;
}
