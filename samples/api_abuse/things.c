/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * things.c - the files, semaphores, windows … that api_abuse's calls need:
 * each made and ended by the calls made for it (ADR-0244)
 */
#include "abuse.h"
#include <stdio.h>
#include <string.h>

/* The two widths' sockets are BSD's and TCP/IP 4.0's. */
#ifdef __x86_64__
#define CLOSE_SOCKET(s) close(s)
#define IOCTL_SIZE(on)
#else
#define CLOSE_SOCKET(s) soclose(s)
#define IOCTL_SIZE(on) , sizeof(on)
#endif

/* A function that any call may be given: it takes nothing and answers 0. */
volatile ULONG_PTR nothing_calls;
ULONG_PTR APIENTRY nothing(void)
{
    nothing_calls++;
    return 0;
}

/* A thread to suspend, resume, wait for and kill: it ends by itself. */
static VOID APIENTRY napper(ULONG_PTR n)
{
    while (n--) DosSleep(20);
}

/* A file of 64 bytes, left closed. */
static void make_file(const char *name)
{
    HFILE h = 0;
    ULONG action = 0, n = 0;
    if (DosOpen((PCSZ)name, &h, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) != NO_ERROR) return;
    DosWrite(h, "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef", 64, &n);
    DosClose(h);
}

/* Requests read into it and write from it after their call is over, so it
 * is no call's data. */
unsigned char *io_buffer;

/* What the calls on names find, and what they make taken away. */
void make_files(void)
{
    make_file("FD1.TMP");
    make_file("DL1.TMP");
    make_file("MV1.TMP");
    DosDelete((PCSZ)"MW1.TMP");
    DosDelete((PCSZ)"CP1.TMP");
    DosCreateDir((PCSZ)"DD1.TMP", NULL);
    DosDeleteDir((PCSZ)"CD1.TMP");
}

/* A socket that never waits. */
static int quiet_socket(int type)
{
    int s = socket(AF_INET, type, 0);
    int on = 1;
    if (s != -1) ioctl(s, FIONBIO, (char *)&on IOCTL_SIZE(on));
    return s;
}

/* The loopback's address, with any free port, or a socket's own. */
static void bind_here(int s, struct sockaddr_in *here)
{
    int n = sizeof *here;
    memset(here, 0, sizeof *here);
    here->sin_family = AF_INET;
    here->sin_addr.s_addr = htonl(0x7F000001);
    bind(s, (struct sockaddr *)here, sizeof *here);
    getsockname(s, (struct sockaddr *)here, (void *)&n);
}

/* The named things, there for the whole run. */
int set_up_things(void)
{
    HEV event = 0, member = 0;
    HMTX mutex = 0;
    HMUX mux = 0;
    HQUEUE queue = 0;
    HPIPE pipe = 0;
    SEMRECORD record;
    PVOID shared = NULL, io = NULL;

    if (DosAllocMem(&io, 2 * PAGE, PAG_READ | PAG_WRITE) || DosSetMem(io, PAGE, PAG_COMMIT | PAG_READ | PAG_WRITE)) return 0;
    io_buffer = (unsigned char *)io + PAGE - IO_BYTES;
    memset(io_buffer, 'i', IO_BYTES);
    make_file(THE_FILE);
    make_files();
    if (DosCreateEventSem((PCSZ)"\\SEM32\\ABUSE\\EV", &event, 0, FALSE)) return 0;
    if (DosCreateEventSem(NULL, &member, DC_SEM_SHARED, TRUE)) return 0;
    if (DosCreateMutexSem((PCSZ)"\\SEM32\\ABUSE\\MTX", &mutex, 0, FALSE)) return 0;
    memset(&record, 0, sizeof record);
    record.hsemCur = (HSEM)(ULONG_PTR)member;
    if (DosCreateMuxWaitSem((PCSZ)"\\SEM32\\ABUSE\\MUX", &mux, 1, &record, DCMW_WAIT_ANY)) return 0;
    if (DosCreateNPipe((PCSZ)"\\PIPE\\ABUSE\\P", &pipe, NP_ACCESS_DUPLEX, NP_NOWAIT | 1, 256, 256, 0)) return 0;
    DosConnectNPipe(pipe);
    if (DosAllocSharedMem(&shared, (PCSZ)"\\SHAREMEM\\ABUSE", PAGE, PAG_COMMIT | PAG_READ | PAG_WRITE)) return 0;
    return DosCreateQueue(&queue, QUE_FIFO, (PCSZ)"\\QUEUES\\ABUSE.QUE") == NO_ERROR;
}

ULONG_PTR make_thing(THREAD *t, int kind)
{
    static volatile ULONG count;
    ULONG n = __atomic_add_fetch(&count, 1, __ATOMIC_RELAXED), action = 0;
    char name[40];

    (void)t;
    switch (kind) {
    case T_HFILE: {
        HFILE h = 0;
        return DosOpen((PCSZ)THE_FILE, &h, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
                       OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) ? 0 : h;
    }
    case T_PFILE: case T_FHLOCK: {
        /* The two of one open. */
        HFILE h = 0;
        FHLOCK lock = 0;
        if (DosProtectOpen((PCSZ)THE_FILE, &h, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
                           OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE | OPEN_FLAGS_PROTECTED_HANDLE, NULL, &lock)) return 0;
        t->things->live[T_PFILE][0] = h;
        t->things->live[T_FHLOCK][0] = lock;
        return kind == T_PFILE ? (ULONG_PTR)h : (ULONG_PTR)lock;
    }
    case T_IOFILE: {
        HFILE h = 0;
        ULONG action = 0;
        make_file("ABUSEIO.DAT");
        return DosOpen((PCSZ)"ABUSEIO.DAT", &h, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
                       OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) ? 0 : h;
    }
    case T_HPIPE: {
        HPIPE h = 0;
        snprintf(name, sizeof name, "\\PIPE\\ABUSE\\P%lu", (unsigned long)n);
        return DosCreateNPipe((PCSZ)name, &h, NP_ACCESS_DUPLEX, NP_NOWAIT | 1, 256, 256, 0) ? 0 : h;
    }
    case T_HEV: {
        HEV h = 0;
        return DosCreateEventSem(NULL, &h, DC_SEM_SHARED, FALSE) ? 0 : (ULONG_PTR)h;
    }
    case T_HSEM: {
        HEV h = 0;
        return DosCreateEventSem(NULL, &h, DC_SEM_SHARED, TRUE) ? 0 : (ULONG_PTR)h;
    }
    case T_HMTX: {
        HMTX h = 0;
        return DosCreateMutexSem(NULL, &h, 0, FALSE) ? 0 : (ULONG_PTR)h;
    }
    case T_HMUX: {
        HMUX h = 0;
        SEMRECORD record;
        memset(&record, 0, sizeof record);
        record.hsemCur = (HSEM)thing(t, T_HSEM);
        return DosCreateMuxWaitSem(NULL, &h, 1, &record, DC_SEM_SHARED | DCMW_WAIT_ANY) ? 0 : (ULONG_PTR)h;
    }
    case T_HQUEUE: {
        HQUEUE h = 0;
        snprintf(name, sizeof name, "\\QUEUES\\ABUSE%lu.QUE", (unsigned long)n);
        return DosCreateQueue(&h, QUE_FIFO, (PCSZ)name) ? 0 : h;
    }
    case T_HTIMER: {
        HTIMER h = 0;
        return DosStartTimer(60000, (HSEM)thing(t, T_HEV), &h) ? 0 : (ULONG_PTR)h;
    }
    case T_HIOQ: {
        HIOQ h = 0;
        return WrpIoOpenQueue(&h, 4, 0) ? 0 : h;
    }
    case T_HDIR: {
        HDIR h = HDIR_CREATE;
        FILEFINDBUF3 found;
        ULONG one = 1;
        return DosFindFirst((PCSZ)"*", &h, FILE_NORMAL, &found, sizeof found, &one, FIL_STANDARD) ? 0 : (ULONG_PTR)h;
    }
    case T_HMODULE: {
        HMODULE h = 0;
        char failed[32];
        return DosLoadModule((PSZ)failed, sizeof failed, (PCSZ)"PMWIN", &h) ? 0 : (ULONG_PTR)h;
    }
    case T_TID: {
        TID tid = 0;
        return DosCreateThread(&tid, (PFNTHREAD)napper, 25, CREATE_READY, 0x4000) ? 0 : tid;
    }
    case T_PID: {
        /* This program once more, doing nothing for a while. */
        RESULTCODES codes;
        static const char arguments[] = SELF "\0nap 100\0";
        memset(&codes, 0, sizeof codes);
        return DosExecPgm(NULL, 0, EXEC_ASYNC, (PCSZ)arguments, NULL, &codes, (PCSZ)SELF) ? 0 : codes.codeTerminate;
    }
    case T_MEMORY: {
        PVOID p = NULL;
        return DosAllocMem(&p, 2 * PAGE, PAG_COMMIT | PAG_READ | PAG_WRITE) ? 0 : (ULONG_PTR)p;
    }
    case T_SHARED: {
        PVOID p = NULL;
        return DosAllocSharedMem(&p, NULL, 2 * PAGE, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_GETTABLE | OBJ_GIVEABLE) ? 0 : (ULONG_PTR)p;
    }
    case T_SOCKET: {
        /* One that talks to itself. */
        struct sockaddr_in here;
        int s = quiet_socket(SOCK_DGRAM);
        if (s == -1) return 0;
        bind_here(s, &here);
        connect(s, (struct sockaddr *)&here, sizeof here);
        return (ULONG_PTR)s;
    }
    case T_LISTENER: {
        struct sockaddr_in here;
        int s = quiet_socket(SOCK_STREAM);
        if (s == -1) return 0;
        bind_here(s, &here);
        listen(s, 2);
        return (ULONG_PTR)s;
    }
    case T_FRESH: {
        int s = quiet_socket(SOCK_STREAM);
        return s == -1 ? 0 : (ULONG_PTR)s;
    }
    case T_HKBD: {
        HKBD h = 0;
        return KbdOpen(&h) ? 0 : h;
    }
    case T_HMOU: {
        HMOU h = 0;
        return MouOpen(NULL, &h) ? 0 : h;
    }
    case T_HVPS: {
        HVPS h = 0;
        return VioCreatePS(&h, 25, 80, 0, 1, 0) ? 0 : h;
    }
    case T_UconvObject: {
        static const UniChar none[1] = { 0 };       /* the process's codepage */
        UconvObject o = 0;
        return UniCreateUconvObject((UniChar *)none, &o) ? 0 : (ULONG_PTR)o;
    }
    case T_LocaleObject: {
        LocaleObject o = NULL;
        return UniCreateLocaleObject(UNI_MBS_STRING_POINTER, "", &o) ? 0 : (ULONG_PTR)o;
    }
    default:
        return make_pm_thing(t, kind);
    }
}

/* Whether a thing that ends by itself is still there. */
int still_there(THREAD *t, int kind, ULONG_PTR h)
{
    TID tid = (TID)h;
    if (kind == T_PID) {
        RESULTCODES codes;
        PID which = 0;
        return DosWaitChild(DCWA_PROCESS, DCWW_NOWAIT, &codes, &which, (PID)h) == ERROR_CHILD_NOT_COMPLETE;
    }
    if (kind == T_TID) return DosWaitThread(&tid, DCWW_NOWAIT) == ERROR_THREAD_NOT_TERMINATED;
    (void)t;
    return pm_still_there(t, kind, h);
}

void end_thing(THREAD *t, int kind, ULONG_PTR h)
{
    (void)t;
    switch (kind) {
    case T_HFILE: case T_IOFILE: DosClose((HFILE)h); break;
    case T_PFILE: DosProtectClose((HFILE)h, (FHLOCK)t->things->live[T_FHLOCK][0]); break;
    case T_HPIPE: DosClose((HFILE)h); break;
    case T_HEV: case T_HSEM: DosCloseEventSem((HEV)h); break;
    case T_HMTX: DosCloseMutexSem((HMTX)h); break;
    case T_HMUX: DosCloseMuxWaitSem((HMUX)h); break;
    case T_HQUEUE: DosCloseQueue((HQUEUE)h); break;
    case T_HTIMER: DosStopTimer((HTIMER)h); break;
    case T_HIOQ: WrpIoCloseQueue((HIOQ)h); break;
    case T_HDIR: DosFindClose((HDIR)h); break;
    case T_HMODULE: DosFreeModule((HMODULE)h); break;
    case T_PID: DosKillProcess(DKP_PROCESS, (PID)h); break;
    case T_MEMORY: case T_SHARED: DosFreeMem((PVOID)h); break;
    case T_SOCKET: case T_LISTENER: case T_FRESH: CLOSE_SOCKET((int)h); break;
    case T_HKBD: KbdClose((HKBD)h); break;
    case T_HMOU: MouClose((HMOU)h); break;
    case T_HVPS: VioDestroyPS((HVPS)h); break;
    case T_UconvObject: UniFreeUconvObject((UconvObject)h); break;
    case T_LocaleObject: UniFreeLocaleObject((LocaleObject)h); break;
    default: end_pm_thing(t, kind, h); break;
    }
}
