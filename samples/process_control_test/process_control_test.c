/* SPDX-License-Identifier: GPL-3.0-or-later */
/* process_control_test.c - priorities, and how a program ends another
 * (ADR-0247 decision 5), at both widths: "ok   what" or "FAIL what: got,
 * wanted" a line. The program starts itself for its other parts: "child X",
 * X one of the cases of `child`. */
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* As tib2_ulpri has it: the class above the level. */
#define PRIORITY(class, level) ((ULONG)(class) << 8 | (level))
#define STACK   0x4000
/* A wait for something that comes at once, in steps. */
#define STEP    20
#define STEPS   500
/* The exit code of a part that waited in vain. */
#define IN_VAIN 77
/* Held by the part "h". */
#define HERE "\\SEM32\\CONTROL\\HERE"

static int passed, failed;
static CHAR program[CCHMAXPATH];

static void is(const char *what, ULONG got, ULONG want)
{
    if (got == want) { passed++; printf("ok   %s\n", what); }
    else { failed++; printf("FAIL %s: %lu, wanted %lu\n", what, (unsigned long)got, (unsigned long)want); }
}

static ULONG own_priority(void)
{
    PTIB tib;
    PPIB pib;
    DosGetInfoBlocks(&tib, &pib);
    return tib->tib_ptib2->tib2_ulpri;
}

/* Until the priority is no longer `from`: what it is then. */
static ULONG changed_from(ULONG from)
{
    for (int i = 0; i < STEPS && own_priority() == from; i++) DosSleep(STEP);
    return own_priority();
}

static PID start(const char *part, ULONG flag, RESULTCODES *result)
{
    CHAR args[CCHMAXPATH + 40], fail[40];
    int n = sprintf(args, "%s", program) + 1;
    APIRET rc;
    n += sprintf(args + n, "child %s", part) + 1;
    args[n] = 0;
    memset(result, 0, sizeof *result);
    rc = DosExecPgm(fail, sizeof fail, flag, (PSZ)args, NULL, result, (PSZ)program);
    if (rc != NO_ERROR) is(part, rc, NO_ERROR);
    return result->codeTerminate;
}

static RESULTCODES waited(PID child)
{
    RESULTCODES result = { 99, 99 };
    PID ended;
    is("DosWaitChild", DosWaitChild(DCWA_PROCESS, DCWW_WAIT, &result, &ended, child), NO_ERROR);
    return result;
}

/* Until part "h" is there, or is not: whether it is as wanted. */
static ULONG is_here(ULONG wanted)
{
    ULONG there = !wanted;
    for (int i = 0; i < STEPS && there != wanted; i++) {
        HEV here = 0;
        there = DosOpenEventSem((PSZ)HERE, &here) == NO_ERROR;
        if (there) DosCloseEventSem(here);
        if (there != wanted) DosSleep(STEP);
    }
    return there;
}

/* The tree of `pid`, a program that waits for part "h", ends with it. */
static void tree_ends(PID pid)
{
    is("a child's child runs", is_here(1), 1);
    is("the tree is ended", DosKillProcess(DKP_PROCESSTREE, pid), NO_ERROR);
    is("-> its child is gone", is_here(0), 0);
    is("-> it says so", waited(pid).codeTerminate, TC_KILLPROCESS);
}

/* CMD.EXE reading from a pipe that nobody writes to, asked to end: how it
 * ended, or 99 when that took it long. */
static ULONG shell_ended(void)
{
    HFILE in = 0, own = (HFILE)-1, from, to;
    CHAR fail[40];
    RESULTCODES result;
    ULONG before, after;

    is("a pipe", DosCreatePipe(&from, &to, 256), NO_ERROR);
    DosDupHandle(in, &own);
    DosDupHandle(from, &in);
    is("CMD.EXE", DosExecPgm(fail, sizeof fail, EXEC_ASYNCRESULT, (PSZ)"CMD.EXE\0", NULL, &result, (PSZ)"CMD.EXE"), NO_ERROR);
    DosDupHandle(own, &in);
    DosClose(own);
    DosClose(from);
    DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &before, sizeof before);
    DosKillProcess(DKP_PROCESS, result.codeTerminate);
    result = waited(result.codeTerminate);
    DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &after, sizeof after);
    DosClose(to);
    return after - before < 4000 ? result.codeTerminate : 99;
}

static volatile ULONG *volatile nowhere = (volatile ULONG *)16;
static volatile ULONG seen;
static void APIENTRY look(ULONG_PTR unused) { (void)unused; seen = own_priority(); }
static void APIENTRY end_thread_1(ULONG_PTR unused) { (void)unused; DosSleep(100); DosKillThread(1); }

/* An exception where no handler is set. */
static int raises(void)
{
    EXCEPTIONREPORTRECORD report;
    PTIB tib;
    PPIB pib;
    DosGetInfoBlocks(&tib, &pib);
    tib->tib_pexchain = (PVOID)END_OF_CHAIN;
    memset(&report, 0, sizeof report);
    report.ExceptionNum = 0xE0001234;
    DosRaiseException(&report);
    return IN_VAIN;
}

static int child(const char *part)
{
    RESULTCODES result;
    HEV here;
    TID tid;
    switch (*part) {
    case 'p': return (int)own_priority();
    /* The priority it started with, and what it was changed to. */
    case 'c': return (int)changed_from(PRIORITY(PRTYC_REGULAR, 0));
    /* A child of its own that waits for the same: its answer. */
    case 'g': start("c", EXEC_SYNC, &result); return (int)result.codeResult;
    /* A program that nothing but another one ends, and its starter. */
    case 'w': DosSleep(STEP * STEPS); return IN_VAIN;
    case 's': return (int)start("w", EXEC_ASYNC, &result);
    case '1': DosCreateThread(&tid, end_thread_1, 0, CREATE_READY, STACK); DosSleep(STEP * STEPS); return IN_VAIN;
    case 't': *nowhere = 1; return IN_VAIN;
    case 'x': return raises();
    /* One that says that it runs, longer than anybody waits for its end, and a starter that waits for it. */
    case 'h': DosCreateEventSem((PSZ)HERE, &here, 0, FALSE); DosSleep(STEP * STEPS * 4); return IN_VAIN;
    case 'i': start("h", EXEC_SYNC, &result); return IN_VAIN;
    /* Whether it hears of thread 1 of the process whose number follows. */
    case 'v': return (int)DosVerifyPidTid((PID)atol(part + 1), 1);
    default:  return IN_VAIN;
    }
}

/* CMD.EXE running part `part` of this program. */
static PID shell_running(const char *part, RESULTCODES *result)
{
    CHAR args[CCHMAXPATH + 60], fail[40];
    int n = sprintf(args, "CMD.EXE") + 1;
    n += sprintf(args + n, "/C %s child %s", program, part) + 1;
    args[n] = 0;
    is("CMD.EXE runs it", DosExecPgm(fail, sizeof fail, EXEC_ASYNCRESULT, (PSZ)args, NULL, result, (PSZ)"CMD.EXE"), NO_ERROR);
    return result->codeTerminate;
}

/* `file`, a package with this program in it: asked and ended as any other, though
 * another process stands for it; it hears of no program but its own. And
 * CMD.EXE running `itself`, this program on drive C. */
static int package(const char *file, const char *itself)
{
    RESULTCODES result;
    PTIB tib;
    PPIB pib;
    CHAR about_us[20];
    PID pid;
    DosGetInfoBlocks(&tib, &pib);
    snprintf(program, sizeof program, "%s", file);

    pid = start("c", EXEC_ASYNCRESULT, &result);
    is("a package's priority", DosSetPriority(PRTYS_PROCESS, PRTYC_FOREGROUNDSERVER, 3, pid), NO_ERROR);
    is("-> its program has it", waited(pid).codeResult, PRIORITY(PRTYC_FOREGROUNDSERVER, 3));

    /* It has run for a while. */
    pid = start("c", EXEC_ASYNCRESULT, &result);
    DosSleep(STEP * 75);
    is("a running package's priority", DosSetPriority(PRTYS_PROCESS, PRTYC_TIMECRITICAL, 2, pid), NO_ERROR);
    is("-> its program has it", waited(pid).codeResult, PRIORITY(PRTYC_TIMECRITICAL, 2));

    pid = start("w", EXEC_ASYNCRESULT, &result);
    for (int i = 0; i < STEPS && DosVerifyPidTid(pid, 1); i++) DosSleep(STEP);
    DosSleep(STEP * 25);
    is("a package is ended", DosKillProcess(DKP_PROCESS, pid), NO_ERROR);
    result = waited(pid);
    is("-> and says so", result.codeTerminate, TC_KILLPROCESS);
    is("-> its program ended itself", result.codeResult, 1);

    sprintf(about_us, "v%lu", (unsigned long)pib->pib_ulpid);
    start(about_us, EXEC_SYNC, &result);
    is("it does not hear of a program outside it", result.codeResult, ERROR_INVALID_PROCID);

    snprintf(program, sizeof program, "%s", itself);
    pid = shell_running("c", &result);
    is("the command interpreter's tree", DosSetPriority(PRTYS_PROCESSTREE, PRTYC_IDLETIME, 6, pid), NO_ERROR);
    is("-> the program it runs has it", waited(pid).codeResult, PRIORITY(PRTYC_IDLETIME, 6));
    tree_ends(shell_running("h", &result));
    return failed ? 1 : 0;
}

/* DosDumpProcess: a report of the program while it goes on (where, and
 * what it holds, the integration test looks at). */
static void dumps(void)
{
    is("no dump while they are off", DosDumpProcess(DDP_PERFORMPROCDUMP, 0, 0), ERROR_INVALID_PARAMETER);
    is("dumps on", DosDumpProcess(DDP_ENABLEPROCDUMP, 0, 0), NO_ERROR);
    is("a dump", DosDumpProcess(DDP_PERFORMPROCDUMP, 0, 0), NO_ERROR);
    is("no other flag", DosDumpProcess(77, 0, 0), ERROR_INVALID_PARAMETER);
    is("dumps off", DosDumpProcess(DDP_DISABLEPROCDUMP, 0, 0), NO_ERROR);
}

static void priorities(void)
{
    RESULTCODES result;
    PID pid;
    TID tid;
    is("a program starts regular", own_priority(), PRIORITY(PRTYC_REGULAR, 0));

    pid = start("c", EXEC_ASYNCRESULT, &result);
    is("a child's priority", DosSetPriority(PRTYS_PROCESS, PRTYC_FOREGROUNDSERVER, 3, pid), NO_ERROR);
    is("-> the child has it", waited(pid).codeResult, PRIORITY(PRTYC_FOREGROUNDSERVER, 3));
    pid = start("g", EXEC_ASYNCRESULT, &result);
    /* Its child may not be there yet: it has the priority from its start then. */
    is("a tree's priority", DosSetPriority(PRTYS_PROCESSTREE, PRTYC_IDLETIME, 4, pid), NO_ERROR);
    is("-> the child's child has it", waited(pid).codeResult, PRIORITY(PRTYC_IDLETIME, 4));

    is("the program's", DosSetPriority(PRTYS_PROCESS, PRTYC_IDLETIME, PRTYD_MAXIMUM, 0), NO_ERROR);
    is("-> it has it", own_priority(), PRIORITY(PRTYC_IDLETIME, 31));
    is("a level past the highest", DosSetPriority(PRTYS_THREAD, PRTYC_NOCHANGE, 5, 0), NO_ERROR);
    is("-> is the highest", own_priority(), PRIORITY(PRTYC_IDLETIME, 31));
    is("a class", DosSetPriority(PRTYS_THREAD, PRTYC_TIMECRITICAL, 5, 1), NO_ERROR);
    is("-> counts from its level 0", own_priority(), PRIORITY(PRTYC_TIMECRITICAL, 5));
    is("the program's again", DosSetPriority(PRTYS_PROCESS, PRTYC_REGULAR, 0, 0), NO_ERROR);
    is("-> passes over a thread that set its own", own_priority(), PRIORITY(PRTYC_TIMECRITICAL, 5));

    is("DosCreateThread", DosCreateThread(&tid, look, 0, CREATE_READY, STACK), NO_ERROR);
    DosWaitThread(&tid, DCWW_WAIT);
    is("-> has the priority of its maker", seen, PRIORITY(PRTYC_TIMECRITICAL, 5));
    start("p", EXEC_SYNC, &result);
    is("a new program has the priority of the thread that starts it", result.codeResult, PRIORITY(PRTYC_TIMECRITICAL, 5));
}

static void ends(void)
{
    RESULTCODES result;
    PID pid;
    int i;

    pid = start("w", EXEC_ASYNCRESULT, &result);
    is("a child is ended", DosKillProcess(DKP_PROCESS, pid), NO_ERROR);
    is("-> and says so", waited(pid).codeTerminate, TC_KILLPROCESS);

    pid = start("w", EXEC_ASYNCRESULT, &result);
    is("a child that hears of requests", DosSetPriority(PRTYS_PROCESS, PRTYC_NOCHANGE, 0, pid), NO_ERROR);
    is("-> is ended", DosKillProcess(DKP_PROCESS, pid), NO_ERROR);
    result = waited(pid);
    is("-> says so too", result.codeTerminate, TC_KILLPROCESS);
    is("-> by itself", result.codeResult, 1);

    tree_ends(start("i", EXEC_ASYNCRESULT, &result));

    is("the command interpreter, waiting for a command, is ended", shell_ended(), TC_KILLPROCESS);

    start("s", EXEC_SYNC, &result);
    pid = result.codeResult;
    is("a program that is no child runs", DosVerifyPidTid(pid, 1), NO_ERROR);
    is("-> is ended", DosKillProcess(DKP_PROCESS, pid), NO_ERROR);
    for (i = 0; i < STEPS && DosVerifyPidTid(pid, 1) == NO_ERROR; i++) DosSleep(STEP);
    is("-> is gone", DosVerifyPidTid(pid, 1), ERROR_INVALID_PROCID);

    start("1", EXEC_SYNC, &result);
    is("the end of thread 1 ends the program", result.codeTerminate, TC_EXIT);
    is("-> with code 0", result.codeResult, 0);
    start("t", EXEC_SYNC, &result);
    is("a program that faults says so", result.codeTerminate, TC_EXCEPTION);
    start("x", EXEC_SYNC, &result);
    is("one that raises what nobody handles too", result.codeTerminate, TC_EXCEPTION);
    DosError(FERR_ENABLEHARDERR | FERR_DISABLEEXCEPTION);
}

int main(int argc, char **argv)
{
    PTIB tib;
    PPIB pib;
    DosGetInfoBlocks(&tib, &pib);
    DosQueryModuleName(pib->pib_hmte, sizeof program, program);
    if (argc == 3 && strcmp(argv[1], "child") == 0) return child(argv[2]);
    if (argc == 4 && strcmp(argv[1], "package") == 0) return package(argv[2], argv[3]);
    dumps();
    ends();
    priorities();
    printf("process_control_test: done %d, %d failed\n", passed, failed);
    return failed ? 1 : 0;
}
