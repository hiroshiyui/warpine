/* SPDX-License-Identifier: GPL-3.0-or-later */
/* session_test.c - DosStartSession, DosSelectSession, DosSetSession and
 * DosStopSession (ADR-0247 decision 5), at both widths: "ok   what" or
 * "FAIL what: got, wanted" a line. It is a Presentation Manager program
 * with a window in the Window List, whose second thread does the checks,
 * and starts itself for its other parts: "part X", X one of those of
 * `part`. */
#define INCL_DOS
#define INCL_DOSERRORS
#define INCL_WIN
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define QUEUE     "\\QUEUES\\SESSION_TEST"
#define SHARED    "\\SHAREMEM\\SESSION_TEST"
#define TITLE     "Session test"
#define STACK     0x10000
/* A wait for something that comes soon, in steps. */
#define STEP      20
#define STEPS     750
#define UNTOUCHED 0xDEADUL
#define WM_CHECKED WM_USER
/* Where a window is asked to be. */
#define X  60
#define Y  70
#define CX 320
#define CY 200

/* What the parts tell this program: their process ids. */
typedef struct { volatile ULONG first, second; } TOLD;

static int passed, failed;
static CHAR program[CCHMAXPATH];
static HAB hab;
static HWND frame;
static HQUEUE queue;
static TOLD *told;

static void is(const char *what, ULONG got, ULONG want)
{
    if (got == want) { passed++; printf("ok   %s\n", what); }
    else { failed++; printf("FAIL %s: %lu, wanted %lu\n", what, (unsigned long)got, (unsigned long)want); }
}

/* Until `condition`, for a while; whether it came true. */
#define SOON(condition) ({ int i_ = 0; while (!(condition) && i_++ < STEPS) DosSleep(STEP); i_ <= STEPS; })

/* ── The parts ─────────────────────────────────────────────────────── */

/* This program's variables: the first one is given another name. */
#define CHANGED '~'
static PCHAR environment(void)
{
    PTIB tib;
    PPIB pib;
    DosGetInfoBlocks(&tib, &pib);
    return pib->pib_pchenv;
}

static ULONG own_id(void)
{
    PTIB tib;
    PPIB pib;
    DosGetInfoBlocks(&tib, &pib);
    return pib->pib_ulpid;
}

static MRESULT EXPENTRY window(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    if (msg == WM_PAINT) {
        RECTL all;
        HPS hps = WinBeginPaint(hwnd, NULLHANDLE, NULL);
        WinQueryWindowRect(hwnd, &all);
        WinFillRect(hps, &all, CLR_WHITE);
        WinEndPaint(hps);
        return 0;
    }
    if (msg == WM_CHECKED) { WinPostMsg(hwnd, WM_QUIT, 0, 0); return 0; }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

static HWND open_window(ULONG flags)
{
    ULONG style = FCF_TITLEBAR | FCF_SYSMENU | FCF_SIZEBORDER | FCF_MINMAX | FCF_TASKLIST | flags;
    HWND client;
    WinRegisterClass(hab, (PSZ)"SessionTest", window, 0, 0);
    return WinCreateStdWindow(HWND_DESKTOP, WS_VISIBLE, &style, (PSZ)"SessionTest", (PSZ)TITLE, 0, NULLHANDLE, 0, &client);
}

static void run_window(void)
{
    QMSG msg;
    while (WinGetMsg(hab, &msg, NULLHANDLE, 0, 0)) WinDispatchMsg(hab, &msg);
    WinDestroyWindow(frame);
}

static TOLD *shared(void)
{
    PVOID at = NULL;
    return DosGetNamedSharedMem(&at, (PSZ)SHARED, PAG_READ | PAG_WRITE) == NO_ERROR ? at : NULL;
}

static APIRET start(STARTDATA *s, ULONG *id) { PID pid; return DosStartSession(s, id, &pid); }

/* `inputs` of this program as a session. */
static STARTDATA session(USHORT related, USHORT where, const char *inputs)
{
    STARTDATA s;
    memset(&s, 0, sizeof s);
    s.Length = sizeof s;
    s.Related = related;
    s.FgBg = where;
    s.PgmName = (PSZ)program;
    s.PgmInputs = (PBYTE)inputs;
    if (related) s.TermQ = (PBYTE)QUEUE;
    return s;
}

/* What the part of the letter does, and its exit code. */
static int part(const char *what)
{
    PSZ value = NULL;
    TOLD *tell = shared();
    ULONG id, n;

    switch (*what) {
    /* Ends at once. */
    case 'e': return 7;
    /* What it has of the program that started it: 1 the changed variable, 2 a file
     * whose handle is the argument, 4 the variable of its own block. */
    case 'i': {
        CHAR byte;
        int has = environment()[0] == CHANGED ? 1 : 0;
        if (DosRead(strtoul(what + 2, NULL, 10), &byte, 1, &n) == NO_ERROR && n == 1 && byte == '!') has += 2;
        if (DosScanEnv((PSZ)"ONLY", &value) == NO_ERROR && strcmp(value, "this") == 0) has += 4;
        return has;
    }
    /* A window, until it is asked to end; 1 when it is where it should be. */
    case 'w': {
        SWP swp;
        HMQ hmq;
        hab = WinInitialize(0);
        hmq = WinCreateMsgQueue(hab, 0);
        frame = open_window(FCF_SHELLPOSITION);
        WinQueryWindowPos(frame, &swp);
        if (tell) tell->first = swp.x == X && swp.y == Y && swp.cx == CX && swp.cy == CY;
        run_window();
        WinDestroyMsgQueue(hmq);
        return 0;
    }
    /* Starts a related session that waits, and ends. */
    case 'p': {
        STARTDATA s = session(SSF_RELATED_CHILD, SSF_FGBG_BACK, "part s ");
        s.TermQ = NULL;
        if (start(&s, &id) != NO_ERROR) return 1;
        SOON(tell->second != 0);
        return 0;
    }
    /* A text program that says who it is and waits. */
    case 's': tell->second = own_id(); DosSleep(60000); return 0;
    /* The same with a window. */
    case 'o': tell->second = own_id(); return part("w");
    default: return 99;
    }
}

/* ── The checks ────────────────────────────────────────────────────── */

/* The next end that the queue tells of: its result, and its session's
 * number in `id`. */
static ULONG ended(ULONG *id)
{
    REQUESTDATA request = { 99, 99 };
    PUSHORT data = NULL;
    ULONG bytes = 0, result;
    BYTE priority;

    *id = 0;
    if (DosReadQueue(queue, &request, &bytes, (PPVOID)&data, 0, DCWW_WAIT, &priority, 0) != NO_ERROR) return UNTOUCHED;
    if (request.ulData != 0 || bytes != 4) return UNTOUCHED;
    *id = data[0];
    result = data[1];
    DosFreeMem(data);
    return result;
}

/* The Window List's entry of a session, in `entry`; whether it has one. */
static BOOL listed(ULONG id, SWENTRY *entry)
{
    static ULONG room[(sizeof(SWBLOCK) + 40 * sizeof(SWENTRY)) / sizeof(ULONG)];
    PSWBLOCK list = (PSWBLOCK)room;
    ULONG n = WinQuerySwitchList(hab, list, sizeof room);
    for (ULONG i = 0; i < n && i < 40; i++) {
        if (list->aswentry[i].swctl.idSession == id) { *entry = list->aswentry[i]; return TRUE; }
    }
    return FALSE;
}

static BOOL in_front(void) { return WinQueryActiveWindow(HWND_DESKTOP) == frame; }

/* Ends of sessions, and what they are given. */
static void starts(void)
{
    STARTDATA s = session(SSF_RELATED_CHILD, SSF_FGBG_BACK, "part e ");
    ULONG id = 0, gone, written;
    PID pid = 0;
    HFILE file;
    CHAR inputs[40];

    is("a session is started", DosStartSession(&s, &id, &pid), NO_ERROR);
    is("its number is its program's", id, pid);
    is("its end is told, with the result", ended(&gone), 7);
    is("and the session's number", gone, id);
    is("then there is no such session", DosSelectSession(id), ERROR_SMG_INVALID_SESSION_ID);

    environment()[0] = CHANGED;
    is("a file", DosOpen((PSZ)"SESSION.TMP", &file, &written, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                           OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL), NO_ERROR);
    DosWrite(file, "!!!!", 4, &written);
    DosSetFilePtr(file, 0, FILE_BEGIN, &written);
    sprintf(inputs, "part i %lu ", (unsigned long)file);
    s = session(SSF_RELATED_CHILD, SSF_FGBG_BACK, inputs);
    is("one with the shell's environment", start(&s, &id), NO_ERROR);
    is("has neither the variables nor the files", ended(&gone), 0);
    s.InheritOpt = SSF_INHERTOPT_PARENT;
    is("one with this program's", start(&s, &id), NO_ERROR);
    is("has both", ended(&gone), 3);
    s.Environment = (PBYTE)"ONLY=this\0";
    s.InheritOpt = SSF_INHERTOPT_SHELL;
    is("one with an environment of its own", start(&s, &id), NO_ERROR);
    is("has that", ended(&gone), 4);
    DosClose(file);
    DosDelete((PSZ)"SESSION.TMP");
}

/* The front, the Window List and the bond. */
static void windows(void)
{
    STARTDATA s = session(SSF_RELATED_CHILD, SSF_FGBG_FORE, "part w ");
    STATUSDATA status = { sizeof status, SET_SESSION_NON_SELECTABLE, SET_SESSION_UNCHANGED };
    SWENTRY child, own;
    ULONG id = 0, gone;

    told->first = 99;
    s.PgmTitle = (PSZ)"The child";
    s.PgmControl = SSF_CONTROL_SETPOS;
    s.InitXPos = X; s.InitYPos = Y; s.InitXSize = CX; s.InitYSize = CY;
    is("this program is in front", SOON(in_front()), 1);
    is("a session with a window", start(&s, &id), NO_ERROR);
    is("which is in the Window List", SOON(listed(id, &child)), 1);
    is("by the title given", strcmp(child.swctl.szSwtitle, "The child"), 0);
    is("at the place given", SOON(told->first != 99) ? told->first : 99, 1);
    is("and in front", SOON(!in_front()), 1);

    is("this program's session is selected", DosSelectSession(0), NO_ERROR);
    is("and in front", SOON(in_front()), 1);
    is("the child is selected", DosSelectSession(id), NO_ERROR);
    is("and in front", SOON(!in_front()), 1);
    is("a parent of the one in front selects itself", DosSelectSession(0), NO_ERROR);
    SOON(in_front());

    is("the child is not to be chosen", DosSetSession(id, &status), NO_ERROR);
    listed(id, &child);
    is("no list shows it", child.swctl.uchVisibility, SWL_INVISIBLE);
    is("and nobody gets it", WinSwitchToProgram(child.hswitch) != 0, 1);
    is("but its parent selects it", DosSelectSession(id), NO_ERROR);
    is("and it is in front", SOON(!in_front()), 1);
    DosSelectSession(0);
    SOON(in_front());
    status.SelectInd = SET_SESSION_SELECTABLE;
    status.BondInd = SET_SESSION_BOND;
    is("it is chosen for its parent", DosSetSession(id, &status), NO_ERROR);
    listed(id, &child);
    is("and listed again", child.swctl.uchVisibility, SWL_VISIBLE);
    listed(own_id(), &own);
    is("the parent is chosen", WinSwitchToProgram(own.hswitch), 0);
    is("and the child in front", SOON(!in_front()), 1);

    is("the child is stopped", DosStopSession(STOP_SESSION_SPECIFIED, id), NO_ERROR);
    ended(&gone);
    is("its end is told", gone, id);
    is("and this program is in front again", SOON(in_front()), 1);
}

/* Who ends with whom, and sessions of others. */
static void relations(void)
{
    STARTDATA s = session(SSF_RELATED_CHILD, SSF_FGBG_BACK, "part p ");
    ULONG id = 0, second = 0, gone;
    PID pid = UNTOUCHED;
    SWENTRY entry;

    told->second = 0;
    is("a session with a child of its own", start(&s, &id), NO_ERROR);
    is("ends", ended(&gone), 0);
    is("and its child does", SOON(DosVerifyPidTid(told->second, 1) != NO_ERROR), 1);

    s.PgmInputs = (PBYTE)"part s ";
    is("two sessions", start(&s, &id), NO_ERROR);
    is("of which", start(&s, &second), NO_ERROR);
    is("all are stopped", DosStopSession(STOP_SESSION_ALL, 0), NO_ERROR);
    ended(&gone);
    ended(&second);
    is("and both end", gone != second && gone != 0 && second != 0, 1);

    /* A text program. */
    s = session(SSF_RELATED_CHILD, SSF_FGBG_BACK, "/C VER");
    s.PgmName = (PSZ)"CMD.EXE";
    s.PgmControl = SSF_CONTROL_NOAUTOCLOSE;
    is("a window that stays", start(&s, &id), NO_ERROR);
    is("has another title when its program has ended", SOON(listed(id, &entry) && strcmp(entry.swctl.szSwtitle, "CMD.EXE") != 0), 1);
    is("and is there until", DosStopSession(STOP_SESSION_SPECIFIED, id), NO_ERROR);
    ended(&gone);
    is("it is stopped", gone, id);

    /* It waits for a command. */
    s.PgmInputs = NULL;
    s.PgmControl = 0;
    is("a text program", start(&s, &id), NO_ERROR);
    SOON(listed(id, &entry));
    DosStopSession(STOP_SESSION_SPECIFIED, id);
    ended(&gone);
    is("is stopped", gone, id);

    told->second = 0;
    s = session(SSF_RELATED_INDEPENDENT, SSF_FGBG_FORE, "part o ");
    id = UNTOUCHED;
    is("an independent session", DosStartSession(&s, &id, &pid), NO_ERROR);
    is("has no number to tell", id, UNTOUCHED);
    is("nor a program's", pid, UNTOUCHED);
    is("it is in front", SOON(told->second != 0 && listed(told->second, &entry) && WinQueryActiveWindow(HWND_DESKTOP) == entry.swctl.hwnd), 1);
    is("where nobody else is put", DosSelectSession(0), ERROR_SMG_NO_TARGET_WINDOW);
    s = session(SSF_RELATED_CHILD, SSF_FGBG_FORE, "part e ");
    is("nor started", start(&s, &id), ERROR_SMG_START_IN_BACKGROUND);
    is("but runs", ended(&gone), 7);
    is("and it is not this program's", DosStopSession(STOP_SESSION_SPECIFIED, told->second), ERROR_SMG_PROCESS_NOT_PARENT);
    DosKillProcess(DKP_PROCESS, told->second);
}

static void APIENTRY checks(ULONG_PTR client)
{
    PVOID at = NULL;
    HMQ hmq;
    hab = WinInitialize(0);
    hmq = WinCreateMsgQueue(hab, 0);
    is("the queue", DosCreateQueue(&queue, QUE_FIFO, (PSZ)QUEUE), NO_ERROR);
    is("shared memory", DosAllocSharedMem(&at, (PSZ)SHARED, 4096, PAG_COMMIT | PAG_READ | PAG_WRITE), NO_ERROR);
    told = at;
    starts();
    windows();
    relations();
    WinDestroyMsgQueue(hmq);
    WinPostMsg((HWND)client, WM_CHECKED, 0, 0);
}

int main(void)
{
    PTIB tib;
    PPIB pib;
    char *args;
    HMQ hmq;
    TID tid;

    DosGetInfoBlocks(&tib, &pib);
    /* The arguments follow the program's name and its NUL. */
    args = pib->pib_pchcmd + strlen(pib->pib_pchcmd) + 1;
    DosQueryModuleName(pib->pib_hmte, sizeof program, program);
    if (strncmp(args, "part ", 5) == 0) return part(args + 5);

    hab = WinInitialize(0);
    hmq = WinCreateMsgQueue(hab, 0);
    frame = open_window(FCF_SHELLPOSITION);
    is("the checks' thread", DosCreateThread(&tid, checks, (ULONG_PTR)WinWindowFromID(frame, FID_CLIENT), CREATE_READY, STACK), NO_ERROR);
    run_window();
    DosWaitThread(&tid, DCWW_WAIT);
    WinDestroyMsgQueue(hmq);
    printf("session_test: done %d, %d failed\n", passed + failed, failed);
    return failed ? 1 : 0;
}
