/* SPDX-License-Identifier: GPL-3.0-or-later */
/* sessions.c - the errors of the calls on sessions. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "kernel_errors.h"

/* No session, mode, option or other value of the kind. */
#define NONE      9999
#define NO_ANSWER 0xFFFFFFFFUL
#define QUEUE     "\\QUEUES\\KERR"
#define SHARED    "\\SHAREMEM\\KERR"

/* This program as a session that waits, or `name`. */
static STARTDATA start_data(USHORT related, PSZ name)
{
    STARTDATA s;
    memset(&s, 0, sizeof s);
    s.Length = sizeof s;
    s.Related = related;
    s.FgBg = SSF_FGBG_BACK;
    s.PgmName = name;
    s.PgmInputs = (PBYTE)"child w ";
    return s;
}

static APIRET start(STARTDATA *s) { ULONG id; PID pid; return DosStartSession(s, &id, &pid); }

/* What a start answers with the USHORT `member` of its data at `value`. */
#define WITH(member, value) \
    (s = start_data(SSF_RELATED_CHILD, this_program()), s.member = (value), start(&s))

static void starts(void)
{
    static CHAR longest[1100];
    CHAR failing[CCHMAXPATH];
    STARTDATA s = start_data(SSF_RELATED_CHILD, this_program());

    memset(longest, 'x', sizeof longest - 1);
    E(DosStartSession, ERROR_INVALID_PARAMETER, "no memory for the number", DosStartSession(&s, NULL, NULL));
    E(DosStartSession, ERROR_INVALID_PARAMETER, "a title of 1099 bytes", WITH(PgmTitle, longest));
    E(DosStartSession, ERROR_INVALID_PARAMETER, "arguments of 1099 bytes", WITH(PgmInputs, (PBYTE)longest));
    E(DosStartSession, ERROR_INVALID_PARAMETER, "a reserved member that is not 0", WITH(Reserved, 1));
    E(DosStartSession, ERROR_SMG_INVALID_DATA_LENGTH, "a length of 9999", WITH(Length, NONE));
    E(DosStartSession, ERROR_SMG_INVALID_RELATED_OPT, "neither related nor independent", WITH(Related, NONE));
    E(DosStartSession, ERROR_SMG_INVALID_START_MODE, "neither in front nor behind", WITH(FgBg, NONE));
    E(DosStartSession, ERROR_SMG_INVALID_TRACE_OPTION, "tracing", WITH(TraceOpt, SSF_TRACEOPT_TRACE));
    E(DosStartSession, ERROR_SMG_INVALID_INHERIT_OPT, "neither the shell's nor its own", WITH(InheritOpt, NONE));
    E(DosStartSession, ERROR_SMG_INVALID_PROGRAM_TYPE, "a DOS session", WITH(SessionType, SSF_TYPE_VDM));
    E(DosStartSession, ERROR_SMG_INVALID_PGM_CONTROL, "a bit that means nothing", WITH(PgmControl, 0x0010));
    E(DosStartSession, ERROR_QUE_NAME_NOT_EXIST, "no such queue", WITH(TermQ, (PBYTE)"\\QUEUES\\NONE"));
    s = start_data(SSF_RELATED_INDEPENDENT, (PSZ)"NOSUCH.EXE");
    s.ObjectBuffer = failing;
    s.ObjectBuffLen = sizeof failing;
    E(DosStartSession, ERROR_FILE_NOT_FOUND, "no such program", start(&s));
    needs("the failing name", strcmp(failing, "NOSUCH.EXE"));
    s = start_data(SSF_RELATED_INDEPENDENT, (PSZ)"C:\\NOSUCH\\NOSUCH.EXE");
    E(DosStartSession, ERROR_PATH_NOT_FOUND, "no such folder", start(&s));
}

void sessions(void)
{
    STARTDATA s = start_data(SSF_RELATED_CHILD, this_program());
    STATUSDATA status = { sizeof status, SET_SESSION_UNCHANGED, SET_SESSION_UNCHANGED };
    CHAR child[20];
    ULONG id = 0;
    PULONG answers;
    PID pid = 0;
    HQUEUE hq;

    starts();
    needs("DosCreateQueue", DosCreateQueue(&hq, QUE_FIFO, (PSZ)QUEUE));
    E(DosStartSession, ERROR_QUE_PROC_NOT_OWNED, "another program's queue", other('Q', ""));

    needs("DosStartSession", DosStartSession(&s, &id, &pid));
    sprintf(child, "%lu", (unsigned long)id);
    E(DosStartSession, ERROR_SMG_PROCESS_NOT_PARENT, "a session whose other program has related ones", other('R', ""));
    E(DosSelectSession, ERROR_SMG_PROCESS_NOT_PARENT, "another program's session", other('S', child));
    E(DosSetSession, ERROR_SMG_PROCESS_NOT_PARENT, "another program's session", other('T', child));
    E(DosStopSession, ERROR_SMG_PROCESS_NOT_PARENT, "another program's session", other('U', child));

    E(DosSelectSession, ERROR_SMG_INVALID_SESSION_ID, "no such session", DosSelectSession(NONE));
    /* This program writes to a file or a pipe, and has no window. */
    E(DosSelectSession, ERROR_SMG_NO_TARGET_WINDOW, "a session without a window", DosSelectSession(0));
    E(DosSetSession, ERROR_SMG_INVALID_SESSION_ID, "no such session", DosSetSession(NONE, &status));
    E(DosSetSession, ERROR_INVALID_PARAMETER, "no data", DosSetSession(id, NULL));
    status.Length = 5;
    E(DosSetSession, ERROR_SMG_INVALID_DATA_LENGTH, "a length of 5", DosSetSession(id, &status));
    status.Length = sizeof status;
    status.SelectInd = 3;
    E(DosSetSession, ERROR_SMG_INVALID_SELECT_OPT, "neither to be chosen nor not", DosSetSession(id, &status));
    status.SelectInd = SET_SESSION_UNCHANGED;
    status.BondInd = 3;
    E(DosSetSession, ERROR_SMG_INVALID_BOND_OPTION, "neither a bond nor none", DosSetSession(id, &status));
    E(DosStopSession, ERROR_SMG_INVALID_SESSION_ID, "no such session", DosStopSession(STOP_SESSION_SPECIFIED, NONE));
    E(DosStopSession, ERROR_SMG_INVALID_STOP_OPTION, "neither one nor all", DosStopSession(NONE, id));
    needs("DosStopSession", DosStopSession(STOP_SESSION_SPECIFIED, id));

    /* A detached program says in shared memory what it was answered. */
    needs("DosAllocSharedMem", DosAllocSharedMem((PPVOID)&answers, (PSZ)SHARED, 4096, PAG_COMMIT | PAG_READ | PAG_WRITE));
    for (int i = 0; i < 4; i++) answers[i] = NO_ANSWER;
    {
        CHAR args[CCHMAXPATH + 16], fail[40];
        RESULTCODES result;
        int n = sprintf(args, "%s", this_program()) + 1;
        n += sprintf(args + n, "child D ") + 1;
        args[n] = 0;
        needs("DosExecPgm", DosExecPgm(fail, sizeof fail, EXEC_BACKGROUND, (PSZ)args, NULL, &result, this_program()));
    }
    for (int i = 0; i < 500 && ((volatile ULONG *)answers)[3] == NO_ANSWER; i++) DosSleep(20);
    E(DosStartSession, ERROR_SMG_INVALID_CALL, "a detached program", answers[0]);
    E(DosSelectSession, ERROR_SMG_INVALID_CALL, "a detached program", answers[1]);
    E(DosSetSession, ERROR_SMG_INVALID_CALL, "a detached program", answers[2]);
    E(DosStopSession, ERROR_SMG_INVALID_CALL, "a detached program", answers[3]);
    DosFreeMem(answers);
    DosCloseQueue(hq);
}

APIRET other_session_call(char op, const char *arg)
{
    STARTDATA s = start_data(SSF_RELATED_CHILD, this_program());
    STATUSDATA status = { sizeof status, SET_SESSION_UNCHANGED, SET_SESSION_UNCHANGED };
    ULONG id = strtoul(arg, NULL, 10);
    PULONG answers;

    switch (op) {
    case 'S': return DosSelectSession(id);
    case 'T': return DosSetSession(id, &status);
    case 'U': return DosStopSession(STOP_SESSION_SPECIFIED, id);
    case 'R': return start(&s);
    case 'Q': s.TermQ = (PBYTE)QUEUE; return start(&s);
    default:
        if (DosGetNamedSharedMem((PPVOID)&answers, (PSZ)SHARED, PAG_READ | PAG_WRITE) != NO_ERROR) return 1;
        answers[0] = start(&s);
        answers[1] = DosSelectSession(0);
        answers[2] = DosSetSession(1, &status);
        answers[3] = DosStopSession(STOP_SESSION_ALL, 0);
        return NO_ERROR;
    }
}
