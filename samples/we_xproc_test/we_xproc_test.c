/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_xproc_test - message parameters past 32 bits between two WE programs
 * (round eight W4, ADR-0188 addendum 10): the desktop protocol carries
 * MPARAMs of 64 bits, so another WE program's window procedure gets them
 * whole.
 *
 * The program starts itself again as a child (the argument "child" in
 * pib_pchcmd). The child shows a client of class "WeXProc" and publishes
 * its handle in named shared memory. The parent then, on the child's
 * window: WinSendMsg with two wide parameters (the child answers whether
 * both came whole), WinSendMsg answered with an MRESULT past 32 bits,
 * which comes back whole (round nine W2, protocol 31), WinPostMsg (the
 * child records it), and
 * WinBroadcastMsg(HWND_DESKTOP, BMSG_POST | BMSG_DESCENDANTS), which its
 * own client gets too. Each check prints an ok / FAIL line through
 * DosWrite, then "done N/M". */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define SHARED_NAME "\\SHAREMEM\\WARPINE_WE_XPROC"
#define WM_ASK      (WM_USER + 1)
#define WM_NOTE     (WM_USER + 2)
#define WM_BCAST    (WM_USER + 3)
#define WM_ENDCHILD (WM_USER + 4)
#define WM_WIDE     (WM_USER + 5)
#define ID_POLL     1
#define POLL_MS     100
#define MAX_POLLS   100

#define LIST_ITEM "In the child"
#define WIDE1 ((MPARAM)(ULONG_PTR)0x0000000123456789ULL)
#define WIDE2 ((MPARAM)(ULONG_PTR)0xFEDCBA9800000042ULL)
/* The child's answer to WM_WIDE: past 32 bits. */
#define WIDE_RESULT ((MRESULT)(ULONG_PTR)0x0000000987654321ULL)

typedef struct {
    volatile ULONG child_client;
    volatile ULONG ready;
    volatile ULONG posted;   /* 1: whole, 2: not */
    volatile ULONG bcast;    /* the same */
    volatile ULONG list;     /* the child's list box, one item */
    char text[32];           /* a buffer both programs have */
} SHARED;

static SHARED *sh;
static int is_child, checks, passed, polls, stage, own_bcast;

static void out(const char *s)
{
    ULONG n;
    DosWrite(1, (PVOID)s, strlen(s), &n);
}

/* One line in one write: the child writes to the same output, and a line
 * written in pieces lets the other's text in between. */
static void check(const char *what, int ok)
{
    char line[200] = "we_xproc_test: ";
    checks++;
    if (ok) passed++;
    strncat(line, what, sizeof(line) - strlen(line) - sizeof(": FAIL\r\n"));
    strcat(line, ok ? ": ok\r\n" : ": FAIL\r\n");
    out(line);
}

static const char *arguments(void)
{
    PTIB ptib;
    PPIB ppib;
    DosGetInfoBlocks(&ptib, &ppib);
    if (ppib->pib_pchcmd == NULL) return "";
    return ppib->pib_pchcmd + strlen(ppib->pib_pchcmd) + 1;
}

static APIRET start_child(void)
{
    PTIB ptib;
    PPIB ppib;
    char me[CCHMAXPATH], args[CCHMAXPATH + 16];
    RESULTCODES res;
    size_t n;

    DosGetInfoBlocks(&ptib, &ppib);
    if (DosQueryModuleName(ppib->pib_hmte, sizeof me, me) != NO_ERROR) return 1;
    memset(args, 0, sizeof args);
    strcpy(args, me);
    n = strlen(me) + 1;
    strcpy(args + n, "child");
    return DosExecPgm(NULL, 0, EXEC_ASYNC, (PSZ)args, NULL, &res, (PSZ)me);
}

static int whole(MPARAM a, MPARAM b) { return a == WIDE1 && b == WIDE2; }

/* The child's list box follows a pointer into shared memory only, and keeps
 * an item's handle whole. */
static void list_checks(HWND list)
{
    char *far_text;
    check("LM_QUERYITEMTEXT into shared memory",
          WinSendMsg(list, LM_QUERYITEMTEXT, MPFROM2SHORT(0, sizeof sh->text), MPFROMP(sh->text)) == (MRESULT)strlen(LIST_ITEM)
              && strcmp(sh->text, LIST_ITEM) == 0);
    if (DosAllocMem((PPVOID)&far_text, sizeof sh->text, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_ANY) != NO_ERROR) far_text = NULL;
    if (far_text) strcpy(far_text, "mine");
    check("... into memory past 4 GB of this program's own: refused, nothing written",
          far_text && WinSendMsg(list, LM_QUERYITEMTEXT, MPFROM2SHORT(0, sizeof sh->text), MPFROMP(far_text)) == 0
              && strcmp(far_text, "mine") == 0);
    check("LM_SETITEMHANDLE with a value past 32 bits", WinSendMsg(list, LM_SETITEMHANDLE, 0, WIDE1) == (MRESULT)TRUE);
    check("... LM_QUERYITEMHANDLE gives it back whole", WinSendMsg(list, LM_QUERYITEMHANDLE, 0, 0) == (MRESULT)WIDE1);
}

/* The parent's checks, once the child is ready. */
static void parent_step(HWND hwnd)
{
    HWND child = (HWND)sh->child_client;
    switch (stage) {
    case 0:
        if (!sh->ready) return;
        check("WinSendMsg to another WE program: both parameters whole",
              WinSendMsg(child, WM_ASK, WIDE1, WIDE2) == (MRESULT)1);
        check("WinSendMsg's MRESULT past 32 bits comes back whole",
              WinSendMsg(child, WM_WIDE, 0, 0) == WIDE_RESULT);
        list_checks((HWND)sh->list);
        check("WinPostMsg to another WE program", WinPostMsg(child, WM_NOTE, WIDE1, WIDE2));
        check("WinBroadcastMsg(HWND_DESKTOP) with wide parameters",
              WinBroadcastMsg(HWND_DESKTOP, WM_BCAST, WIDE1, WIDE2, BMSG_POST | BMSG_DESCENDANTS));
        stage = 1;
        return;
    case 1:
        if (!sh->posted || !sh->bcast || !own_bcast) {
            if (polls < MAX_POLLS) return;
        }
        check("... the posted message's parameters arrived whole", sh->posted == 1);
        check("... the broadcast's too", sh->bcast == 1);
        check("... and the broadcast reached this program's own client whole", own_bcast == 1);
        WinPostMsg(child, WM_ENDCHILD, 0, 0);
        stage = 2;
        WinPostMsg(hwnd, WM_QUIT, 0, 0);
        return;
    }
}

static MRESULT EXPENTRY client_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    switch (msg) {
    case WM_ASK:
        return (MRESULT)(ULONG_PTR)whole(mp1, mp2);
    case WM_WIDE:
        return WIDE_RESULT;
    case WM_NOTE:
        sh->posted = whole(mp1, mp2) ? 1 : 2;
        return 0;
    case WM_BCAST:
        if (is_child) sh->bcast = whole(mp1, mp2) ? 1 : 2;
        else own_bcast = whole(mp1, mp2) ? 1 : 2;
        return 0;
    case WM_ENDCHILD:
        WinPostMsg(hwnd, WM_QUIT, 0, 0);
        return 0;
    case WM_TIMER:
        if (!is_child) {
            polls++;
            parent_step(hwnd);
        }
        return 0;
    case WM_PAINT: {
        RECTL rc;
        HPS hps = WinBeginPaint(hwnd, NULLHANDLE, &rc);
        WinFillRect(hps, &rc, CLR_PALEGRAY);
        WinEndPaint(hps);
        return 0;
    }
    }
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

int main(void)
{
    HAB hab;
    HMQ hmq;
    QMSG qmsg;
    HWND frame, client;
    ULONG flags = FCF_TITLEBAR | FCF_SYSMENU;
    PVOID mem;
    char line[64];

    is_child = strcmp(arguments(), "child") == 0;
    if (is_child) {
        if (DosGetNamedSharedMem(&mem, (PSZ)SHARED_NAME, PAG_READ | PAG_WRITE) != NO_ERROR) return 2;
    } else {
        if (DosAllocSharedMem(&mem, (PSZ)SHARED_NAME, sizeof(SHARED), PAG_COMMIT | PAG_READ | PAG_WRITE) != NO_ERROR) {
            out("we_xproc_test: no shared memory\r\n");
            return 2;
        }
        memset(mem, 0, sizeof(SHARED));
    }
    sh = (SHARED *)mem;

    hab = WinInitialize(0);
    hmq = WinCreateMsgQueue(hab, 0);
    WinRegisterClass(hab, "WeXProc", client_proc, CS_SIZEREDRAW, 0);
    frame = WinCreateStdWindow(HWND_DESKTOP, WS_VISIBLE, &flags, "WeXProc",
                               is_child ? "WE program B" : "WE program A", 0, NULLHANDLE, 0, &client);
    WinSetWindowPos(frame, HWND_TOP, is_child ? 340 : 20, 100, 300, 160, SWP_MOVE | SWP_SIZE | SWP_SHOW);
    if (is_child) {
        sh->list = WinCreateWindow(client, WC_LISTBOX, "", 0, 0, 0, 100, 60, client, HWND_TOP, 1, NULL, NULL);
        WinSendMsg(sh->list, LM_INSERTITEM, MPFROMSHORT(LIT_END), MPFROMP(LIST_ITEM));
        sh->child_client = (ULONG)client;
        sh->ready = 1;
    } else {
        WinStartTimer(hab, client, ID_POLL, POLL_MS);
        if (start_child() != NO_ERROR) out("we_xproc_test: cannot start the child\r\n");
    }
    while (WinGetMsg(hab, &qmsg, NULLHANDLE, 0, 0))
        WinDispatchMsg(hab, &qmsg);
    if (!is_child) {
        sprintf(line, "we_xproc_test: done %d/%d\r\n", passed, checks);
        out(line);
    }
    WinDestroyWindow(frame);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    return 0;
}
