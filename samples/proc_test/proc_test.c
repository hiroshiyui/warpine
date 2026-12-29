/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * proc_test.c - processes (ADR-0090): a child's whole exit code reaches
 * its parent, and signal exceptions reach the parent and other processes
 * of the session.
 *
 * The program starts copies of itself; a copy's mode is the command line's
 * second string at pib_pchcmd ("child <mode> [arg]"), never argv.
 *
 *   child exit <n>       DosExit(EXIT_PROCESS, n)
 *   child signalparent   XCPT_SIGNAL_BREAK to its parent; an unknown pid
 *                        is ERROR_INVALID_PROCID; exits 0 when both held
 *   child sleeper        a handler and the signal focus; posts the ready
 *                        semaphore; exits 0x1234 when XCPT_SIGNAL_BREAK
 *                        came (1 after 10 s without)
 *   child sendto <pid>   XCPT_SIGNAL_BREAK to <pid>; exits with the rc
 *   child nap <ms> <n>   DosSleep(ms), then exits n
 *   child grandparent <ms>  starts "child nap <ms> 0" (EXEC_ASYNC) and
 *                        exits 5 at once: a process tree outliving its root
 *   child pkgparent <wap>  outside packages (ADR-0169 decision 5): a
 *                        handler and the signal focus; runs <wap> (this
 *                        program in a package) as "child pkgsignal", prints
 *                        "proc_test: package's rc <rc>" (its signal to
 *                        this, its parent) and whether the signal came,
 *                        then checks that an ordinary child still reaches it
 *   child pathinfo <path>  prints "proc_test: pathinfo <path> <rc>" for
 *                        DosQueryPathInfo of it (a package's view of the
 *                        drives, ADR-0169)
 *   child pkgsignal      in a package: XCPT_SIGNAL_BREAK to its parent,
 *                        outside the package; then a sleeper it started
 *                        itself is still in reach; exits with the first
 *                        rc when the rest held (1 when not)
 *
 * The parent checks the exit codes (EXEC_SYNC, DosWaitChild for one child
 * and for any child), that its handler got the child's signal, and that a
 * sibling's signal reached the sleeper. Then (code review 2026-12-08):
 * DCWA_PROCESSTREE waits for the child its pid names, not one that ended
 * first, and for the child's own children too (ADR-0090 addendum
 * 2026-12-10: a child ending at once whose child naps 1.5 s), where
 * DCWA_PROCESS returns with the child alone; a wait for any child skips a child started with EXEC_ASYNC, whose
 * result is discarded; CMD.EXE runs with the environment given (EXEC_SYNC)
 * and as a child with a process id of its own (EXEC_ASYNCRESULT).
 *
 * Output: "proc_test: <name>: ok" / "... FAIL got <v> want <v>", then
 * "proc_test: done <passed>/<total>".
 */
#define INCL_DOS
#define INCL_DOSEXCEPTIONS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define READY_SEM "\\SEM32\\PROCTEST\\READY"

static int passed = 0, total = 0;
static volatile ULONG got_signal;

static void check(const char *what, ULONG got, ULONG want)
{
    total++;
    if (got == want) { passed++; printf("proc_test: %s: ok\n", what); }
    else printf("proc_test: %s: FAIL got %lu want %lu\n", what, got, want);
    fflush(stdout);
}

static ULONG APIENTRY handler(PEXCEPTIONREPORTRECORD rep, PEXCEPTIONREGISTRATIONRECORD reg,
                              PCONTEXTRECORD ctx, PVOID unused)
{
    (void)reg; (void)ctx; (void)unused;
    if (rep->ExceptionNum == XCPT_SIGNAL) {
        got_signal = rep->ExceptionInfo[0];
        DosAcknowledgeSignalException(rep->ExceptionInfo[0]);
        return XCPT_CONTINUE_EXECUTION;
    }
    return XCPT_CONTINUE_SEARCH;
}

/* The command line's arguments: the second string at pib_pchcmd. */
static const char *command_args(PPIB *pppib)
{
    PTIB ptib;
    DosGetInfoBlocks(&ptib, pppib);
    if ((*pppib)->pib_pchcmd == NULL) return "";
    return (*pppib)->pib_pchcmd + strlen((*pppib)->pib_pchcmd) + 1;
}

/* Start a copy of this program in `mode`; EXEC_SYNC fills `res`, the
   asynchronous modes put the child's pid in res->codeTerminate. */
static APIRET start(ULONG how, const char *mode, RESULTCODES *res)
{
    PTIB ptib;
    PPIB ppib;
    char me[CCHMAXPATH], args[CCHMAXPATH + 64], *p;
    DosGetInfoBlocks(&ptib, &ppib);
    if (DosQueryModuleName(ppib->pib_hmte, sizeof(me), me) != NO_ERROR) return 1;
    memset(args, 0, sizeof(args));
    strcpy(args, me);
    p = args + strlen(me) + 1;
    strcpy(p, "child ");
    strcat(p, mode);
    return DosExecPgm(NULL, 0, how, (PSZ)args, NULL, res, (PSZ)me);
}

/* Run CMD.EXE with `how`, its arguments `cmdline` and environment `env`
   (a double-NUL block, or NULL for this program's). */
static APIRET start_cmd(ULONG how, const char *cmdline, PSZ env, RESULTCODES *res)
{
    char args[128];
    memset(args, 0, sizeof(args));
    strcpy(args, "CMD.EXE");
    strcpy(args + 8, cmdline);
    return DosExecPgm(NULL, 0, how, (PSZ)args, env, res, (PSZ)"CMD.EXE");
}

/* DosWaitChild by pid, by tree and for any child; CMD.EXE's starts. */
static void wait_and_shell(void)
{
    RESULTCODES res, waited;
    PID ended, napper, quick;
    APIRET rc;
    ULONG i;
    static char env[] = "PROCTEST=7\0\0";

    check("start a child that naps (EXEC_ASYNCRESULT)", start(EXEC_ASYNCRESULT, "nap 1500 7", &res), NO_ERROR);
    napper = res.codeTerminate;
    check("start a child that ends at once", start(EXEC_ASYNCRESULT, "exit 3", &res), NO_ERROR);
    quick = res.codeTerminate;
    check("DosWaitChild(DCWA_PROCESSTREE, the napper)", DosWaitChild(DCWA_PROCESSTREE, DCWW_WAIT, &waited, &ended, napper), NO_ERROR);
    check("-> the napper, not the child that ended first", ended, napper);
    check("-> its exit code 7", waited.codeResult, 7);
    check("DosWaitChild(DCWA_PROCESS, the other)", DosWaitChild(DCWA_PROCESS, DCWW_WAIT, &waited, &ended, quick), NO_ERROR);
    check("-> its exit code 3", waited.codeResult, 3);

    /* A tree outliving its root: DCWA_PROCESSTREE waits for the grandchild
       too, DCWA_PROCESS for the child alone. */
    {
        ULONG t0, t1;
        PID root;
        check("start a child whose child naps (EXEC_ASYNCRESULT)", start(EXEC_ASYNCRESULT, "grandparent 1500", &res), NO_ERROR);
        root = res.codeTerminate;
        DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &t0, sizeof(t0));
        check("DosWaitChild(DCWA_PROCESSTREE, it)", DosWaitChild(DCWA_PROCESSTREE, DCWW_WAIT, &waited, &ended, root), NO_ERROR);
        DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &t1, sizeof(t1));
        check("-> its exit code 5", waited.codeResult, 5);
        check("-> only after its napping child ended", t1 - t0 >= 1200, 1);
        check("start it again", start(EXEC_ASYNCRESULT, "grandparent 1500", &res), NO_ERROR);
        root = res.codeTerminate;
        DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &t0, sizeof(t0));
        check("DosWaitChild(DCWA_PROCESS, it)", DosWaitChild(DCWA_PROCESS, DCWW_WAIT, &waited, &ended, root), NO_ERROR);
        DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &t1, sizeof(t1));
        check("-> at once, without its child", t1 - t0 < 1000, 1);
    }

    check("start a child whose result is discarded (EXEC_ASYNC)", start(EXEC_ASYNC, "exit 9", &res), NO_ERROR);
    rc = ERROR_CHILD_NOT_COMPLETE;
    for (i = 0; i < 200 && rc == ERROR_CHILD_NOT_COMPLETE; i++) {
        rc = DosWaitChild(DCWA_PROCESS, DCWW_NOWAIT, &waited, &ended, 0);
        if (rc == ERROR_CHILD_NOT_COMPLETE) DosSleep(50);
    }
    check("-> a wait for any child does not return it", rc, ERROR_WAIT_NO_CHILDREN);
    check("DosWaitChild with a bad action", DosWaitChild(7, DCWW_NOWAIT, &waited, &ended, 0), ERROR_INVALID_DATA);
    check("DosWaitChild with a bad option", DosWaitChild(DCWA_PROCESS, 7, &waited, &ended, 0), ERROR_INVALID_DATA);

    check("CMD.EXE /C, EXEC_SYNC, with an environment", start_cmd(EXEC_SYNC, "/C EXIT %PROCTEST%", (PSZ)env, &res), NO_ERROR);
    check("-> it saw the environment (exit code 7)", res.codeResult, 7);
    res.codeTerminate = 0;
    check("CMD.EXE /C, EXEC_ASYNCRESULT", start_cmd(EXEC_ASYNCRESULT, "/C EXIT 42", NULL, &res), NO_ERROR);
    check("-> it has a process id", res.codeTerminate != 0, 1);
    check("DosWaitChild(CMD.EXE)", DosWaitChild(DCWA_PROCESS, DCWW_WAIT, &waited, &ended, res.codeTerminate), NO_ERROR);
    check("-> its exit code 42", waited.codeResult, 42);
}

/* In a package: its parent, outside it, is out of reach (Landlock's
   signal scope; the parent reports the rc), a sleeper it started is not. */
static int package_signals(PPIB ppib)
{
    RESULTCODES res, waited;
    PID ended, sleeper;
    HEV ready;
    APIRET to_parent = DosSendSignalException(ppib->pib_ulppid, XCPT_SIGNAL_BREAK);
    check("DosCreateEventSem(ready)", DosCreateEventSem((PSZ)READY_SEM, &ready, 0, FALSE), NO_ERROR);
    check("start the sleeper", start(EXEC_ASYNCRESULT, "sleeper", &res), NO_ERROR);
    sleeper = res.codeTerminate;
    check("-> it is ready", DosWaitEventSem(ready, 10000), NO_ERROR);
    check("the package signals the sleeper it started", DosSendSignalException(sleeper, XCPT_SIGNAL_BREAK), NO_ERROR);
    DosWaitChild(DCWA_PROCESS, DCWW_WAIT, &waited, &ended, sleeper);
    check("-> the sleeper got it (exit code 0x1234)", waited.codeResult, 0x1234);
    DosCloseEventSem(ready);
    return passed == total ? (int)to_parent : 1;
}

/* Outside packages: start the package and hear whether it signalled. */
static int package_parent(const char *wap)
{
    EXCEPTIONREGISTRATIONRECORD rec;
    RESULTCODES res;
    ULONG times, i;
    char args[CCHMAXPATH + 32], *p;
    memset(&rec, 0, sizeof(rec));
    rec.ExceptionHandler = handler;
    DosSetExceptionHandler(&rec);
    DosSetSignalExceptionFocus(SIG_SETFOCUS, &times);
    memset(args, 0, sizeof(args));
    strcpy(args, wap);
    p = args + strlen(wap) + 1;
    strcpy(p, "child pkgsignal");
    check("start the package", DosExecPgm(NULL, 0, EXEC_SYNC, (PSZ)args, NULL, &res, (PSZ)wap), NO_ERROR);
    printf("proc_test: package's rc %lu\n", res.codeResult);
    for (i = 0; i < 20 && got_signal == 0; i++) DosSleep(50);
    printf("proc_test: signalled by the package %s\n", got_signal ? "yes" : "no");
    got_signal = 0;
    check("start an ordinary child that signals", start(EXEC_SYNC, "signalparent", &res), NO_ERROR);
    for (i = 0; i < 200 && got_signal == 0; i++) DosSleep(50);
    check("-> it reaches this program", got_signal, XCPT_SIGNAL_BREAK);
    DosUnsetExceptionHandler(&rec);
    printf("proc_test: done %d/%d\n", passed, total);
    return passed == total ? 0 : 1;
}

/* "runwap PATH": start the package PATH ("child exit 7") and print its
 * DosExecPgm result and exit code (a package starting another, K3). */
static int run_package(const char *wap)
{
    RESULTCODES res;
    char args[CCHMAXPATH + 32], *p;
    APIRET rc;
    memset(args, 0, sizeof(args));
    memset(&res, 0, sizeof(res));
    strcpy(args, wap);
    p = args + strlen(wap) + 1;
    strcpy(p, "child exit 7");
    rc = DosExecPgm(NULL, 0, EXEC_SYNC, (PSZ)args, NULL, &res, (PSZ)wap);
    printf("proc_test: runwap rc=%lu code=%lu\n", rc, res.codeResult);
    return 0;
}

/* "leavewap PATH": start the package PATH ("child nap 4000 0") and end at
 * once, leaving it to run. */
static int leave_package(const char *wap)
{
    RESULTCODES res;
    char args[CCHMAXPATH + 32];
    memset(args, 0, sizeof(args));
    memset(&res, 0, sizeof(res));
    strcpy(args, wap);
    strcpy(args + strlen(wap) + 1, "child nap 4000 0");
    printf("proc_test: leavewap rc=%lu\n", DosExecPgm(NULL, 0, EXEC_ASYNC, (PSZ)args, NULL, &res, (PSZ)wap));
    return 0;
}

static int child_main(const char *mode, PPIB ppib)
{
    EXCEPTIONREGISTRATIONRECORD rec;
    ULONG times, i;
    HEV ready = 0;
    if (strncmp(mode, "exit ", 5) == 0) {
        DosExit(EXIT_PROCESS, strtoul(mode + 5, NULL, 10));
    }
    if (strcmp(mode, "signalparent") == 0) {
        APIRET to_parent = DosSendSignalException(ppib->pib_ulppid, XCPT_SIGNAL_BREAK);
        APIRET unknown = DosSendSignalException(9999, XCPT_SIGNAL_BREAK);
        return (to_parent == NO_ERROR && unknown == ERROR_INVALID_PROCID) ? 0 : 1;
    }
    if (strcmp(mode, "sleeper") == 0) {
        memset(&rec, 0, sizeof(rec));
        rec.ExceptionHandler = handler;
        DosSetExceptionHandler(&rec);
        DosSetSignalExceptionFocus(SIG_SETFOCUS, &times);
        if (DosOpenEventSem((PSZ)READY_SEM, &ready) == NO_ERROR) {
            DosPostEventSem(ready);
            DosCloseEventSem(ready);
        }
        for (i = 0; i < 200 && got_signal == 0; i++) DosSleep(50);
        DosUnsetExceptionHandler(&rec);
        return got_signal == XCPT_SIGNAL_BREAK ? 0x1234 : 1;
    }
    if (strncmp(mode, "grandparent ", 12) == 0) {
        RESULTCODES r;
        char nap[32];
        sprintf(nap, "nap %lu 0", strtoul(mode + 12, NULL, 10));
        if (start(EXEC_ASYNC, nap, &r) != NO_ERROR) return 1;
        DosExit(EXIT_PROCESS, 5);
    }
    if (strncmp(mode, "nap ", 4) == 0) {
        char *end;
        ULONG ms = strtoul(mode + 4, &end, 10);
        DosSleep(ms);
        return (int)strtoul(end, NULL, 10);
    }
    if (strncmp(mode, "sendto ", 7) == 0) {
        return (int)DosSendSignalException(strtoul(mode + 7, NULL, 10), XCPT_SIGNAL_BREAK);
    }
    if (strcmp(mode, "pkgsignal") == 0) return package_signals(ppib);
    if (strncmp(mode, "pathinfo ", 9) == 0) {
        FILESTATUS3 fs;
        printf("proc_test: pathinfo %s %lu\n", mode + 9, DosQueryPathInfo((PSZ)(mode + 9), FIL_STANDARD, &fs, sizeof(fs)));
        return 0;
    }
    if (strncmp(mode, "pkgparent ", 10) == 0) return package_parent(mode + 10);
    if (strncmp(mode, "runwap ", 7) == 0) return run_package(mode + 7);
    if (strncmp(mode, "leavewap ", 9) == 0) return leave_package(mode + 9);
    return 99;
}

int main(void)
{
    PPIB ppib;
    const char *args = command_args(&ppib);
    RESULTCODES res, waited;
    PID ended, sleeper, sender;
    EXCEPTIONREGISTRATIONRECORD rec;
    ULONG times, i;
    HEV ready;
    char mode[32];

    if (strncmp(args, "child ", 6) == 0) return child_main(args + 6, ppib);

    /* Whole exit codes. */
    check("EXEC_SYNC", start(EXEC_SYNC, "exit 74565", &res), NO_ERROR);
    check("-> codeTerminate TC_EXIT", res.codeTerminate, TC_EXIT);
    check("-> the whole exit code 0x12345", res.codeResult, 0x12345);
    check("EXEC_ASYNCRESULT", start(EXEC_ASYNCRESULT, "exit 66051", &res), NO_ERROR);
    check("DosWaitChild(DCWA_PROCESS)", DosWaitChild(DCWA_PROCESS, DCWW_WAIT, &waited, &ended, res.codeTerminate), NO_ERROR);
    check("-> the whole exit code 0x10203", waited.codeResult, 0x10203);
    check("EXEC_ASYNCRESULT again", start(EXEC_ASYNCRESULT, "exit 258", &res), NO_ERROR);
    check("DosWaitChild(DCWA_PROCESSTREE)", DosWaitChild(DCWA_PROCESSTREE, DCWW_WAIT, &waited, &ended, 0), NO_ERROR);
    check("-> that child", ended, res.codeTerminate);
    check("-> its whole exit code 258", waited.codeResult, 258);

    /* A child signals its parent. */
    memset(&rec, 0, sizeof(rec));
    rec.ExceptionHandler = handler;
    DosSetExceptionHandler(&rec);
    DosSetSignalExceptionFocus(SIG_SETFOCUS, &times);
    got_signal = 0;
    check("start the signalling child", start(EXEC_ASYNCRESULT, "signalparent", &res), NO_ERROR);
    for (i = 0; i < 200 && got_signal == 0; i++) DosSleep(50);
    check("the parent's handler got XCPT_SIGNAL_BREAK", got_signal, XCPT_SIGNAL_BREAK);
    DosWaitChild(DCWA_PROCESS, DCWW_WAIT, &waited, &ended, res.codeTerminate);
    check("-> the child's sends: parent ok, unknown pid ERROR_INVALID_PROCID", waited.codeResult, 0);
    DosSetSignalExceptionFocus(SIG_UNSETFOCUS, &times);
    DosUnsetExceptionHandler(&rec);

    /* A child signals its sibling. */
    check("DosCreateEventSem(ready)", DosCreateEventSem((PSZ)READY_SEM, &ready, 0, FALSE), NO_ERROR);
    check("start the sleeper", start(EXEC_ASYNCRESULT, "sleeper", &res), NO_ERROR);
    sleeper = res.codeTerminate;
    check("-> it is ready", DosWaitEventSem(ready, 10000), NO_ERROR);
    sprintf(mode, "sendto %lu", sleeper);
    check("start the sender", start(EXEC_ASYNCRESULT, mode, &res), NO_ERROR);
    sender = res.codeTerminate;
    DosWaitChild(DCWA_PROCESS, DCWW_WAIT, &waited, &ended, sender);
    check("-> its DosSendSignalException to the sibling", waited.codeResult, NO_ERROR);
    DosWaitChild(DCWA_PROCESS, DCWW_WAIT, &waited, &ended, sleeper);
    check("-> the sleeper got it (exit code 0x1234)", waited.codeResult, 0x1234);
    DosCloseEventSem(ready);

    wait_and_shell();

    printf("proc_test: done %d/%d\n", passed, total);
    return passed == total ? 0 : 1;
}
