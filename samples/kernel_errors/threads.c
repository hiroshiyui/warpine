/* SPDX-License-Identifier: GPL-3.0-or-later */
/* threads.c - the errors of the calls on threads, processes, signals,
 * exception handlers and the system's values. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "kernel_errors.h"

/* No process, thread, signal or other value of the kind. */
#define NONE  9999
/* A page no thread can write: reserved, not committed. */
static PULONG no_page;

static void APIENTRY worker(ULONG_PTR unused) { (void)unused; }
static void APIENTRY not_added(ULONG unused) { (void)unused; }

static void threads(void)
{
    TID tid;

    E(DosCreateThread, ERROR_PROTECTION_VIOLATION, "no memory for the thread's id", DosCreateThread(no_page, worker, 0, CREATE_READY, 8192));
    E(DosCreateThread, ERROR_NOT_ENOUGH_MEMORY, "a stack of 2 GB", DosCreateThread(&tid, worker, 0, CREATE_READY, 0x7FFFF000UL));
    needs("DosCreateThread", DosCreateThread(&tid, worker, 0, CREATE_SUSPENDED, 8192));
    E(DosWaitThread, ERROR_THREAD_NOT_TERMINATED, "a thread that runs, and no waiting", DosWaitThread(&tid, DCWW_NOWAIT));
    E(DosSuspendThread, ERROR_INVALID_THREADID, "no such thread", DosSuspendThread(NONE));
    E(DosResumeThread, ERROR_INVALID_THREADID, "no such thread", DosResumeThread(NONE));
    needs("DosResumeThread", DosResumeThread(tid));
    needs("DosWaitThread", DosWaitThread(&tid, DCWW_WAIT));
    E(DosWaitThread, ERROR_INVALID_THREADID, "a thread that was waited for", DosWaitThread(&tid, DCWW_WAIT));
    E(DosResumeThread, ERROR_NOT_FROZEN, "a thread that is not suspended", DosResumeThread(1));
    E(DosKillThread, ERROR_INVALID_THREADID, "no such thread", DosKillThread(NONE));
    E(DosKillThread, ERROR_INVALID_THREADID, "itself", DosKillThread(1));
    E(DosExitCritSec, ERROR_CRITSEC_UNDERFLOW, "outside a section", DosExitCritSec());
}

static void priorities(void)
{
    E(DosSetPriority, ERROR_INVALID_SCOPE, "no such scope", DosSetPriority(NONE, 0, 0, 0));
    E(DosSetPriority, ERROR_INVALID_PCLASS, "no such class", DosSetPriority(PRTYS_THREAD, NONE, 0, 0));
    E(DosSetPriority, ERROR_INVALID_PDELTA, "a change of 32 levels", DosSetPriority(PRTYS_THREAD, 0, 32, 0));
    E(DosSetPriority, ERROR_INVALID_THREADID, "no such thread", DosSetPriority(PRTYS_THREAD, 0, 0, NONE));
    E(DosSetPriority, ERROR_INVALID_PROCID, "no such process", DosSetPriority(PRTYS_PROCESS, 0, 0, NONE));
}

/* A child, started without waiting for it: `op` is what it does. */
static PID child(char op)
{
    CHAR args[2 * CCHMAXPATH + 16], fail[40];
    RESULTCODES result = { 0, 0 };
    int n = sprintf(args, "%s", this_program()) + 1;
    n += sprintf(args + n, "child %c ", op) + 1;
    args[n] = 0;
    needs("DosExecPgm", DosExecPgm(fail, sizeof fail, EXEC_ASYNCRESULT, (PSZ)args, NULL, &result, this_program()));
    return result.codeTerminate;
}

static void processes(void)
{
    CHAR own[20];
    PTIB tib;
    PPIB pib;
    RESULTCODES result;
    PID pid, ended;
    APIRET rc;

    DosGetInfoBlocks(&tib, &pib);
    sprintf(own, "%lu", (unsigned long)pib->pib_ulpid);
    E(DosWaitChild, ERROR_WAIT_NO_CHILDREN, "no child", DosWaitChild(DCWA_PROCESS, DCWW_WAIT, &result, &ended, 0));
    E(DosWaitChild, ERROR_INVALID_DATA, "no such way to wait", DosWaitChild(NONE, DCWW_WAIT, &result, &ended, 0));
    E(DosWaitChild, ERROR_INVALID_PROCID, "no such child", DosWaitChild(DCWA_PROCESS, DCWW_WAIT, &result, &ended, NONE));
    E(DosKillProcess, ERROR_INVALID_DATA, "neither a process nor a tree", DosKillProcess(NONE, NONE));
    E(DosKillProcess, ERROR_INVALID_PROCID, "no such process", DosKillProcess(DKP_PROCESS, NONE));
    /* The child asks it of this program, which started it. */
    E(DosKillProcess, ERROR_NOT_DESCENDANT, "the tree of a program that is no child", other('k', own));
    E(DosSetPriority, ERROR_NOT_DESCENDANT, "the tree of a program that is no child", other('p', own));
    E(DosSendSignalException, ERROR_INVALID_SIGNAL_NUMBER, "no signal to send", DosSendSignalException(pib->pib_ulpid, NONE));
    E(DosSendSignalException, ERROR_INVALID_PROCID, "no such process", DosSendSignalException(NONE, XCPT_SIGNAL_INTR));
    E(DosVerifyPidTid, ERROR_INVALID_PROCID, "no such process", DosVerifyPidTid(NONE, 1));
    E(DosVerifyPidTid, ERROR_INVALID_THREADID, "no such thread", DosVerifyPidTid(pib->pib_ulpid, NONE));

    pid = child('w');
    E(DosWaitChild, ERROR_CHILD_NOT_COMPLETE, "a child that runs, and no waiting", DosWaitChild(DCWA_PROCESS, DCWW_NOWAIT, &result, &ended, pid));
    while ((rc = DosKillProcess(DKP_PROCESS, pid)) == NO_ERROR) DosSleep(20);
    E(DosKillProcess, ERROR_ZOMBIE_PROCESS, "a child that has ended", rc);
    needs("DosWaitChild", DosWaitChild(DCWA_PROCESS, DCWW_WAIT, &result, &ended, pid));
}

static void handlers(void)
{
    EXCEPTIONREGISTRATIONRECORD record;
    ULONG times;
    APIRET rc;

    memset(&record, 0, sizeof record);
    E(DosUnsetExceptionHandler, ERROR_INVALID_PARAMETER, "a handler that is not set", DosUnsetExceptionHandler(&record));
    E(DosUnwindException, ERROR_INVALID_FUNCTION, "a handler that is not set", DosUnwindException(&record, NULL, NULL));
    E(DosUnwindException, ERROR_INVALID_PARAMETER, "no memory for the report", DosUnwindException(END_OF_CHAIN, NULL, (PEXCEPTIONREPORTRECORD)no_page));
    E(DosAcknowledgeSignalException, ERROR_INVALID_SIGNAL_NUMBER, "no such signal", DosAcknowledgeSignalException(NONE));
    E(DosSetSignalExceptionFocus, ERROR_INVALID_FUNCTION, "neither set nor unset", DosSetSignalExceptionFocus(NONE, &times));
    E(DosSetSignalExceptionFocus, ERROR_ALREADY_RESET, "unset once more than set", DosSetSignalExceptionFocus(SIG_UNSETFOCUS, &times));
    E(DosExitMustComplete, ERROR_ALREADY_RESET, "outside a section", DosExitMustComplete(&times));
    while ((rc = DosEnterMustComplete(&times)) == NO_ERROR) ;
    E(DosEnterMustComplete, ERROR_NESTING_TOO_DEEP, "65535 sections in one another", rc);
    while (DosExitMustComplete(&times) == NO_ERROR) ;
    E(DosExitList, ERROR_INVALID_FUNCTION, "no such thing to do with it", DosExitList(NONE & 0xFF, NULL));
    E(DosExitList, ERROR_INVALID_DATA, "a routine that is not on it", DosExitList(EXLST_REMOVE, not_added));
}

static void values(void)
{
    ULONG words[QSV_MAX_COMP_LENGTH + 1], class, action, locus;
    PULONG own;
    PSZ value;
    DATETIME when;
    APIRET rc;

    E(DosQuerySysInfo, ERROR_INVALID_PARAMETER, "no such value", DosQuerySysInfo(0, 1, words, sizeof words));
    E(DosQuerySysInfo, ERROR_INVALID_PARAMETER, "from the last to the first", DosQuerySysInfo(2, 1, words, sizeof words));
    E(DosQuerySysInfo, ERROR_BUFFER_OVERFLOW, "room for one of two", DosQuerySysInfo(1, 2, words, sizeof words[0]));
    E(DosDumpProcess, ERROR_INVALID_PARAMETER, "dumps are off", DosDumpProcess(DDP_PERFORMPROCDUMP, 0, 0));
    E(DosSysCtl, ERROR_INVALID_FUNCTION, "no such function", DosSysCtl(NONE, NULL));
    E(DosSetExceptionHandler, ERROR_INVALID_PARAMETER, "no memory for the record", DosSetExceptionHandler((PEXCEPTIONREGISTRATIONRECORD)no_page));
    E(DosRaiseException, ERROR_INVALID_PARAMETER, "no memory for the report", DosRaiseException((PEXCEPTIONREPORTRECORD)no_page));
    E(DosDevConfig, ERROR_INVALID_PARAMETER, "no such device", DosDevConfig(words, NONE));
    E(DosError, ERROR_INVALID_PARAMETER, "a reserved bit", DosError(NONE & ~3));
    E(DosErrClass, ERROR_INVALID_PARAMETER, "no memory for one of the answers", DosErrClass(ERROR_FILE_NOT_FOUND, &class, &action, no_page));
    E(DosBeep, ERROR_INVALID_FREQUENCY, "a tone of 1 Hz", DosBeep(1, 1));
    E(DosScanEnv, ERROR_ENVVAR_NOT_FOUND, "no such variable", DosScanEnv((PSZ)"ERRNONE", &value));
    needs("DosGetDateTime", DosGetDateTime(&when));
    when.month = 13;
    E(DosSetDateTime, ERROR_TS_DATETIME, "a month 13", DosSetDateTime(&when));
    E(DosAllocThreadLocalMemory, ERROR_INVALID_PARAMETER, "more than 8 words", DosAllocThreadLocalMemory(9, &own));
    while ((rc = DosAllocThreadLocalMemory(8, &own)) == NO_ERROR) ;
    E(DosAllocThreadLocalMemory, ERROR_NOT_ENOUGH_MEMORY, "the 32 words are in use", rc);
    E(DosFreeThreadLocalMemory, ERROR_INVALID_PARAMETER, "none that was given", DosFreeThreadLocalMemory(words));
    E(DosTmrQueryFreq, ERROR_INVALID_PARAMETER, "no memory for the answer", DosTmrQueryFreq(no_page));
    E(DosTmrQueryTime, ERROR_INVALID_PARAMETER, "no memory for the answer", DosTmrQueryTime((PQWORD)no_page));
    (void)locus;
}

APIRET other_thread_call(char op, const char *arg)
{
    PID pid = strtoul(arg, NULL, 10);
    switch (op) {
    case 'k': return DosKillProcess(DKP_PROCESSTREE, pid);
    case 'p': return DosSetPriority(PRTYS_PROCESSTREE, 0, 0, pid);
    default:  return DosSleep(10000);
    }
}

void threads_and_processes(void)
{
    PVOID page;
    needs("DosAllocMem", DosAllocMem(&page, 4096, PAG_READ | PAG_WRITE));
    no_page = page;
    threads();
    priorities();
    processes();
    handlers();
    values();
    DosFreeMem(page);
}
