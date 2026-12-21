/* SPDX-License-Identifier: GPL-3.0-or-later */
/* dde_width_test - DDE's initiate between a 32-bit program and a WE one
 * (round thirty). A DDEINIT holds two pointers, so its layout differs
 * between the widths: 16 bytes in a 32-bit program, 24 in a WE one. The
 * one WinDdeInitiate gives another program is written at the sender's
 * width and rewritten at the receiver's when its message arrives.
 *
 * The program is built at both widths. The parent's argument names the
 * other build, which it starts beside itself as its child (the argument
 * "child" in pib_pchcmd). The child shows a client and publishes its
 * handle in named shared memory. The parent calls WinDdeInitiate with a
 * conversation context; the child checks the DDEINIT it gets and answers
 * with WinDdeRespond, whose DDEINIT the parent checks. Each check prints
 * an ok / FAIL line through DosWrite, then "done N/M". */
#define INCL_WIN
#define INCL_DOS
#include <os2.h>
#include <string.h>

#define SHARED_NAME "\\SHAREMEM\\WARPINE_DDE_WIDTH"
#define ID_POLL   1
#define POLL_MS   100
#define MAX_POLLS 100
#define WM_ENDCHILD (WM_USER + 1)

typedef struct {
    volatile ULONG child_client;
    volatile ULONG ready;
    volatile ULONG initiate;   /* 1: the DDEINIT was whole, 2: not */
} SHARED;

static SHARED *sh;
static int is_child, checks, passed, polls, stage, ack;
static HWND server;

static void out(const char *s)
{
    ULONG n;
    DosWrite(1, (PVOID)s, strlen(s), &n);
}

/* One line in one write: the child writes to the same output, and a line
 * written in pieces lets the other's text in between. */
static void check(const char *what, int ok)
{
    char line[200] = "dde_width_test: ";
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

/* Start `name`, which lies beside this program, as the child. */
static APIRET start_child(const char *name)
{
    PTIB ptib;
    PPIB ppib;
    char path[CCHMAXPATH], args[CCHMAXPATH + 16];
    RESULTCODES res;
    char *slash;

    while (*name == ' ') name++;
    DosGetInfoBlocks(&ptib, &ppib);
    if (DosQueryModuleName(ppib->pib_hmte, sizeof path, path) != NO_ERROR) return 1;
    slash = strrchr(path, '\\');
    if (slash == NULL || strlen(name) == 0 || (size_t)(slash - path) + strlen(name) + 2 > sizeof path) return 1;
    strcpy(slash + 1, name);
    memset(args, 0, sizeof args);
    strcpy(args, path);
    strcpy(args + strlen(path) + 1, "child");
    return DosExecPgm(NULL, 0, EXEC_ASYNC, (PSZ)args, NULL, &res, (PSZ)path);
}

static int names(PDDEINIT init, const char *topic)
{
    return init != NULL && init->cb == sizeof(DDEINIT) && init->pszAppName != NULL && init->pszTopic != NULL
           && strcmp((const char *)init->pszAppName, "Width") == 0 && strcmp((const char *)init->pszTopic, topic) == 0;
}

static void parent_step(HWND hwnd)
{
    CONVCONTEXT ctx;
    switch (stage) {
    case 0:
        if (!sh->ready) return;
        memset(&ctx, 0, sizeof ctx);
        ctx.cb = sizeof ctx;
        ctx.idCountry = 81;
        ctx.usCodepage = 932;
        check("WinDdeInitiate to a program of the other width", WinDdeInitiate(hwnd, (PCSZ)"Width", (PCSZ)"Topic", &ctx));
        check("... its DDEINIT arrived at the receiver's layout: both names and the context", sh->initiate == 1);
        check("... and WinDdeRespond's at this program's, from the server's window",
              ack == 1 && server == (HWND)sh->child_client);
        WinPostMsg((HWND)sh->child_client, WM_ENDCHILD, 0, 0);
        stage = 1;
        WinPostMsg(hwnd, WM_QUIT, 0, 0);
        return;
    }
}

static MRESULT EXPENTRY client_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    switch (msg) {
    case WM_DDE_INITIATE: {
        PDDEINIT init = (PDDEINIT)PVOIDFROMMP(mp2);
        /* The parent's own client gets its initiate too. */
        if (is_child) {
            sh->initiate = names(init, "Topic") && init->offConvContext != 0
                           && DDEI_PCONVCONTEXT(init)->cb == sizeof(CONVCONTEXT)
                           && DDEI_PCONVCONTEXT(init)->idCountry == 81
                           && DDEI_PCONVCONTEXT(init)->usCodepage == 932 ? 1 : 2;
            WinDdeRespond(HWNDFROMMP(mp1), hwnd, (PCSZ)"Width", (PCSZ)"Ack", NULL);
        }
        if (init != NULL) DosFreeMem(init);
        return 0;
    }
    case WM_DDE_INITIATEACK: {
        PDDEINIT init = (PDDEINIT)PVOIDFROMMP(mp2);
        server = HWNDFROMMP(mp1);
        ack = names(init, "Ack") && init->offConvContext == 0 ? 1 : 2;
        if (init != NULL) DosFreeMem(init);
        return (MRESULT)TRUE;
    }
    case WM_ENDCHILD:
        WinPostMsg(hwnd, WM_QUIT, 0, 0);
        return 0;
    case WM_TIMER:
        /* The child ends by itself if the parent never tells it to. */
        if (is_child) {
            if (++polls > 2 * MAX_POLLS) WinPostMsg(hwnd, WM_QUIT, 0, 0);
            return 0;
        }
        {
            if (++polls > MAX_POLLS && stage == 0) {
                check("the child came up", 0);
                WinPostMsg(hwnd, WM_QUIT, 0, 0);
                stage = 1;
            } else {
                parent_step(hwnd);
            }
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
    const char *args = arguments();

    while (*args == ' ') args++;
    is_child = strcmp(args, "child") == 0;
    if (is_child) {
        if (DosGetNamedSharedMem(&mem, (PSZ)SHARED_NAME, PAG_READ | PAG_WRITE) != NO_ERROR) return 2;
    } else {
        if (DosAllocSharedMem(&mem, (PSZ)SHARED_NAME, sizeof(SHARED), PAG_COMMIT | PAG_READ | PAG_WRITE) != NO_ERROR) {
            out("dde_width_test: no shared memory\r\n");
            return 2;
        }
        memset(mem, 0, sizeof(SHARED));
    }
    sh = (SHARED *)mem;

    hab = WinInitialize(0);
    hmq = WinCreateMsgQueue(hab, 0);
    WinRegisterClass(hab, (PCSZ)"DdeWidth", client_proc, CS_SIZEREDRAW, 0);
    frame = WinCreateStdWindow(HWND_DESKTOP, WS_VISIBLE, &flags, (PCSZ)"DdeWidth",
                               (PCSZ)(is_child ? "DDE server" : "DDE client"), 0, NULLHANDLE, 0, &client);
    WinSetWindowPos(frame, HWND_TOP, is_child ? 340 : 20, 100, 300, 160, SWP_MOVE | SWP_SIZE | SWP_SHOW);
    if (is_child) {
        sh->child_client = (ULONG)client;
        sh->ready = 1;
        WinStartTimer(hab, client, ID_POLL, POLL_MS);
    } else {
        check(sizeof(PVOID) == 8 ? "this program's DDEINIT is 24 bytes" : "this program's DDEINIT is 16 bytes",
              sizeof(DDEINIT) == (sizeof(PVOID) == 8 ? 24 : 16));
        WinStartTimer(hab, client, ID_POLL, POLL_MS);
        if (start_child(args) != NO_ERROR) out("dde_width_test: cannot start the child\r\n");
    }
    while (WinGetMsg(hab, &qmsg, NULLHANDLE, 0, 0))
        WinDispatchMsg(hab, &qmsg);
    if (!is_child) {
        strcpy(line, "dde_width_test: done ");
        line[21] = (char)('0' + passed);
        line[22] = '/';
        line[23] = (char)('0' + checks);
        strcpy(line + 24, "\r\n");
        out(line);
    }
    WinDestroyWindow(frame);
    WinDestroyMsgQueue(hmq);
    WinTerminate(hab);
    return 0;
}
