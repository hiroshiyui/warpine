/* SPDX-License-Identifier: GPL-3.0-or-later */
/* samples/we_places - the three-place test (ADR-0213 addendum 2026-12-19,
 * round eighteen): a WE program's call must answer the same wherever its
 * memory is. Each call of calls.inc (generated from Warpine's table of WE
 * calls by src/loader/we_places.rs: the calls that take their memory
 * anywhere) is made three times, its pointers
 *   - below 4 GB (DosAllocMem),
 *   - in the pool's window at 4 GB (OBJ_ANY, ADR-0187),
 *   - in the reservation area at 512 GB (WRP_OBJ_AREA, ADR-0210),
 * with the same values, and the three answers are compared: the result,
 * and every byte of the data its pointers name (but what calls.inc marks
 * as made anew each time: a handle, the time; of those, whether the call
 * wrote them at all is compared). Each argument has a slot
 * of its own in the place's block, twice its data's size: a byte written
 * past the data fails the call too.
 * An ok or FAIL line a call, then "we_places: done".
 *   we_places       DOSCALLS' calls
 *   we_places pm    PMWIN's and PMGPI's, with a message queue and a window
 * Open Watcom builds no 64-bit code, so only GCC and clang build it. */
#define INCL_DOS
#define INCL_WIN
#define INCL_GPI
#include <os2.h>
#include <os2/warpine.h>
#include <stdio.h>
#include <string.h>

/* The most arguments a listed call takes, and each one's slot. */
#define MAX_ARGS 10
#define MAX_DATA 4096
#define SLOT (2 * MAX_DATA)
#define BLOCK (MAX_ARGS * SLOT)
#define PLACES 3
/* Where the pool's window and the reservation area begin. */
#define WINDOW_BASE 0x100000000UL
#define AREA_BASE 0x8000000000UL

typedef ULONG_PTR (*PLACEFN)(ULONG_PTR, ULONG_PTR, ULONG_PTR, ULONG_PTR, ULONG_PTR,
                             ULONG_PTR, ULONG_PTR, ULONG_PTR, ULONG_PTR, ULONG_PTR);
/* A call by its name, whatever its prototype: its arguments are integers
 * and pointers, which System V passes alike. */
#define F(name) ((PLACEFN)(void (*)(void))name)

/* An argument: a value, a value the set-up made, a string, data, or a
 * pointer into another argument's string. */
enum { A_VALUE, A_SETUP, A_STRING, A_DATA, A_INSIDE };
#define AF_VOLATILE 1  /* made anew each time: not compared */
#define AF_PER_PLACE 2 /* a string whose %c is the place's digit */
typedef struct {
    unsigned char kind, flags;
    unsigned short size;
    unsigned long long value;
    const char *text;
} PLACEARG;
#define VALUE(v) { A_VALUE, 0, 0, (v), 0 }
#define SETUP(s) { A_SETUP, 0, 0, (s), 0 }
#define STRING(s, fl) { A_STRING, (fl), 0, 0, (s) }
#define DATA(n, fl) { A_DATA, (fl), (n), 0, 0 }
#define INSIDE(arg, at) { A_INSIDE, 0, (at), (arg), 0 }

/* A 32-bit word put into an argument's data before the call: `value`, what
 * the set-up made (1), or a pointer into the place's own data (2). */
typedef struct {
    unsigned char arg;
    unsigned short at;
    unsigned char from;
    unsigned value;
} PLACEPOKE;
#define IN_PLACE(arg, at) ((arg) * SLOT + (at))

/* What the set-up made. */
enum { S_FILE, S_PFILE, S_LOCK, S_HDIR, S_NPIPE, S_EVENT, S_EVENT2, S_MUTEX, S_MUX, S_HMTE, S_QUEUE, S_UCONV,
       S_HAB, S_HWND, S_FRAME, S_HPS, S_ATOMS, S_PROC, S_HBUS, S_HMQ, S_HIMI, S_PRINTER, S_HIOQ, S_COUNT };
/* What is done before each of a call's three turns. */
enum { B_NONE, B_REWIND, B_POST, B_FIND, B_ELEMENT, B_QUEUE, B_RESULT };
/* How the result is compared: the same value, not at all, or as a
 * pointer into argument (result - R_INTO)'s data. */
enum { R_SAME, R_VOLATILE, R_INTO };

typedef struct {
    const char *name;
    PLACEFN fn;
    unsigned char argc, pm, before, result;
    PLACEARG arg[MAX_ARGS];
    unsigned char pokes;
    PLACEPOKE poke[8];
} PLACECALL;

static const PLACECALL calls[] = {
#include "calls.inc"
};

static const char *const place_name[PLACES] = { "below 4 GB", "in the window", "in the area" };
static ULONG_PTR setup[S_COUNT];
static unsigned char *block[PLACES];
/* What each place's turn left: the result and the arguments' data. */
static ULONG_PTR result[PLACES];
static unsigned char left[PLACES][MAX_ARGS][MAX_DATA];
/* A place's block as it was given to the call. */
static unsigned char given[BLOCK];
static int failed, succeeded, made;

static void fail(const PLACECALL *c, const char *what, int place, int arg)
{
    if (arg >= 0) printf("FAIL %s: %s %s, argument %d\n", c->name, what, place_name[place], arg);
    else printf("FAIL %s: %s %s (0x%llx, below 4 GB 0x%llx)\n", c->name, what, place_name[place],
                (unsigned long long)result[place], (unsigned long long)result[0]);
}

static MRESULT EXPENTRY places_proc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2)
{
    return WinDefWindowProc(hwnd, msg, mp1, mp2);
}

/* A file of 64 bytes, left closed. */
static void make_file_of(const char *name, const char *data, ULONG cb)
{
    HFILE h = 0;
    ULONG action = 0, n = 0;
    if (DosOpen((PCSZ)name, &h, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) != NO_ERROR) return;
    DosWrite(h, data, cb, &n);
    DosClose(h);
}

static void make_file(const char *name)
{
    make_file_of(name, "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef", 64);
}

static void set_up_dos(void)
{
    HFILE file = 0;
    HPIPE pipe = 0;
    HEV event = 0, event2 = 0;
    HMTX mutex = 0;
    HMUX mux = 0;
    ULONG action = 0;
    HFILE pfile = 0;
    FHLOCK lock = 0;
    HQUEUE queue = 0;
    SEMRECORD record;
    PTIB tib = NULL;
    PPIB pib = NULL;
    UconvObject uconv = NULL;
    UniChar none[1] = { 0 };
    char name[16];

    /* A message file without messages (ADR-0105): version 1, its index at 32, its size 32. */
    static const char messages[33] = "WARPMSG\x1A" "\1\0" "\0\0" "APP\0" "\1\0\0\0" "\0\0\0\0" "\40\0\0\0" "\40\0\0\0";
    make_file_of("PLACES.MSG", messages, 32);
    make_file("PLACES.DAT");
    for (int p = 0; p < PLACES; p++) {
        /* What DosForceDelete, DosDelete, DosMove and DosDeleteDir take,
         * one each a place. */
        snprintf(name, sizeof name, "FD%d.TMP", p); make_file(name);
        snprintf(name, sizeof name, "DL%d.TMP", p); make_file(name);
        snprintf(name, sizeof name, "MV%d.TMP", p); make_file(name);
        snprintf(name, sizeof name, "DD%d.TMP", p); DosCreateDir((PCSZ)name, NULL);
    }
    DosOpen((PCSZ)"PLACES.DAT", &file, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
            OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL);
    /* The same file once more, with a lock for the DosProtect calls. */
    DosProtectOpen((PCSZ)"PLACES.DAT", &pfile, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
                   OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE | OPEN_FLAGS_PROTECTED_HANDLE, NULL, &lock);
    DosCreateNPipe((PCSZ)"\\PIPE\\PLACES", &pipe, NP_ACCESS_DUPLEX, NP_NOWAIT | 1, 256, 256, 0);
    DosCreateEventSem((PCSZ)"\\SEM32\\PLACES\\EV", &event, 0, FALSE);
    /* Shared, as a named muxwait's semaphores and a timer's must be. */
    DosCreateEventSem(NULL, &event2, DC_SEM_SHARED, TRUE);
    DosCreateMutexSem((PCSZ)"\\SEM32\\PLACES\\MTX", &mutex, 0, FALSE);
    record.hsemCur = (HSEM)(ULONG_PTR)event2;
    record.ulUser = 7;
    DosCreateMuxWaitSem((PCSZ)"\\SEM32\\PLACES\\MUX", &mux, 1, &record, DCMW_WAIT_ANY);
    DosCreateQueue(&queue, QUE_FIFO, (PCSZ)"\\QUEUES\\PLACES.QUE");
    /* The process codepage's. */
    UniCreateUconvObject(none, &uconv);
    DosGetInfoBlocks(&tib, &pib);
    setup[S_QUEUE] = queue;
    setup[S_UCONV] = (ULONG_PTR)uconv;
    setup[S_FILE] = file;
    setup[S_PFILE] = pfile;
    setup[S_LOCK] = lock;
    setup[S_HDIR] = HDIR_CREATE;
    setup[S_NPIPE] = pipe;
    setup[S_EVENT] = event;
    setup[S_EVENT2] = event2;
    setup[S_MUTEX] = mutex;
    setup[S_MUX] = mux;
    setup[S_HMTE] = pib ? pib->pib_hmte : 0;
}

static void clean_up_dos(void)
{
    char name[16];
    if (setup[S_HDIR] != HDIR_CREATE) DosFindClose((HDIR)setup[S_HDIR]);
    DosClose((HFILE)setup[S_FILE]);
    DosProtectClose((HFILE)setup[S_PFILE], (FHLOCK)setup[S_LOCK]);
    DosClose((HFILE)setup[S_NPIPE]);
    DosCloseQueue((HQUEUE)setup[S_QUEUE]);
    UniFreeUconvObject((UconvObject)setup[S_UCONV]);
    DosDelete((PCSZ)"PLACES.DAT");
    DosDelete((PCSZ)"PLACES.MSG");
    for (int p = 0; p < PLACES; p++) {
        /* What the calls made, and what a failed one left. */
        static const char *const made_names[] = { "CP%d.TMP", "MW%d.TMP", "FD%d.TMP", "DL%d.TMP", "MV%d.TMP" };
        for (unsigned i = 0; i < sizeof made_names / sizeof made_names[0]; i++) {
            snprintf(name, sizeof name, made_names[i], p);
            DosDelete((PCSZ)name);
        }
        snprintf(name, sizeof name, "DD%d.TMP", p);
        DosDeleteDir((PCSZ)name);
    }
}

static int set_up_pm(void)
{
    HAB hab = WinInitialize(0);
    HMQ hmq = WinCreateMsgQueue(hab, 0);
    ULONG flags = FCF_TITLEBAR | FCF_SIZEBORDER;
    HWND client = NULLHANDLE, frame;
    if (!hab || !hmq || !WinRegisterClass(hab, (PCSZ)"PlacesClass", places_proc, 0, 0)) return 0;
    frame = WinCreateStdWindow(HWND_DESKTOP, 0, &flags, (PCSZ)"PlacesClass", (PCSZ)"places", 0, NULLHANDLE, 1, &client);
    if (!frame || !client) return 0;
    WinSetWindowPos(frame, HWND_TOP, 40, 40, 300, 200, SWP_MOVE | SWP_SIZE);
    setup[S_HAB] = hab;
    setup[S_FRAME] = frame;
    setup[S_HWND] = client;
    setup[S_HPS] = WinGetPS(client);
    setup[S_HMQ] = hmq;
    {
        HIMI himi = NULLHANDLE;
        if (ImGetInstance(client, &himi) || !himi) return 0;
        setup[S_HIMI] = himi;
    }
    {
        PSZ port = (PSZ)"PDF";
        setup[S_PRINTER] = DevOpenDC(hab, OD_INFO, (PCSZ)"*", 1, &port, NULLHANDLE);
        if (!setup[S_PRINTER]) return 0;
    }
    setup[S_ATOMS] = WinQuerySystemAtomTable();
    setup[S_PROC] = (ULONG_PTR)places_proc;
    {
        HBUS hbus = 0;
        if (WrpBusOpen(&hbus) != NO_ERROR) return 0;
        setup[S_HBUS] = hbus;
    }
    {
        /* What asynchronous I/O writes to. */
        HFILE file = 0;
        ULONG action = 0;
        make_file("PLACESIO.DAT");
        if (DosOpen((PCSZ)"PLACESIO.DAT", &file, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
                    OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) != NO_ERROR) return 0;
        setup[S_FILE] = file;
    }
    return 1;
}

/* What a call needs done before each of its turns, so that each finds
 * what the first found. */
static void before(int what)
{
    ULONG n = 0;
    switch (what) {
    case B_REWIND:
        DosSetFilePtr((HFILE)setup[S_FILE], 0, FILE_BEGIN, &n);
        DosProtectSetFilePtr((HFILE)setup[S_PFILE], 0, FILE_BEGIN, &n, (FHLOCK)setup[S_LOCK]);
        break;
    case B_QUEUE: case B_RESULT: {
        /* A new queue; with one result, that of a write of 16 bytes. */
        static const char text[] = "0123456789abcdef";
        WRPIOREQUEST r = { sizeof r, WRPIO_WRITE, (ULONG)setup[S_FILE], 16, (PVOID)text, 7, 0 };
        HIOQ q = 0;
        if (setup[S_HIOQ]) WrpIoCloseQueue((HIOQ)setup[S_HIOQ]);
        setup[S_HIOQ] = WrpIoOpenQueue(&q, 4, 0) == NO_ERROR ? q : 0;
        if (what == B_RESULT) WrpIoStart(q, &r, 1, &n);
        break;
    }
    case B_POST:
        DosPostEventSem((HEV)setup[S_EVENT]);
        break;
    case B_ELEMENT: {
        /* One element in the queue, its data the same each turn (the
         * queue passes the address on, unread). */
        static char data[4] = "abc";
        DosPurgeQueue((HQUEUE)setup[S_QUEUE]);
        DosWriteQueue((HQUEUE)setup[S_QUEUE], 5, sizeof data, data, 0);
        break;
    }
    case B_FIND: {
        /* A search at its first entry: DosFindNext gives the second. */
        static FILEFINDBUF3 first;
        HDIR h = HDIR_CREATE;
        n = 1;
        if (setup[S_HDIR] != HDIR_CREATE) DosFindClose((HDIR)setup[S_HDIR]);
        if (DosFindFirst((PCSZ)"*", &h, FILE_NORMAL, &first, sizeof first, &n, FIL_STANDARD) != NO_ERROR) h = HDIR_CREATE;
        setup[S_HDIR] = h;
        break;
    }
    default:
        break;
    }
}

/* One turn of `c` with its pointers in place `p`. */
static void turn(const PLACECALL *c, int p)
{
    ULONG_PTR a[MAX_ARGS] = { 0 };
    unsigned char *base = block[p];

    memset(base, 0, BLOCK);
    before(c->before);
    for (int i = 0; i < c->argc; i++) {
        const PLACEARG *g = &c->arg[i];
        unsigned char *slot = base + (size_t)i * SLOT;
        switch (g->kind) {
        case A_VALUE: a[i] = (ULONG_PTR)g->value; break;
        case A_SETUP: a[i] = setup[g->value]; break;
        case A_STRING:
            if (g->flags & AF_PER_PLACE) snprintf((char *)slot, MAX_DATA, g->text, '0' + p);
            else snprintf((char *)slot, MAX_DATA, "%s", g->text);
            a[i] = (ULONG_PTR)slot;
            break;
        case A_INSIDE: a[i] = (ULONG_PTR)(base + (size_t)g->value * SLOT + g->size); break;
        default:
            /* What is made anew starts as a pattern, so that a call
             * writing zeros there has still written it. */
            if (g->flags & AF_VOLATILE) memset(slot, 0xA5, g->size);
            a[i] = (ULONG_PTR)slot;
            break;
        }
    }
    for (int k = 0; k < c->pokes; k++) {
        const PLACEPOKE *w = &c->poke[k];
        unsigned v = w->from == 1 ? (unsigned)setup[w->value] : w->value;
        const unsigned char *in_place = base + w->value;
        unsigned char *at = base + (size_t)w->arg * SLOT + w->at;
        if (w->from == 2) memcpy(at, &in_place, sizeof in_place);
        else memcpy(at, &v, sizeof v);
    }
    memcpy(given, base, BLOCK);
    result[p] = c->fn(a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7], a[8], a[9]);
    if (c->result >= R_INTO) result[p] -= (ULONG_PTR)(base + (size_t)(c->result - R_INTO) * SLOT);
    else result[p] = (ULONG)result[p];
    memset(left[p], 0, sizeof left[p]);
    for (int i = 0; i < c->argc; i++) {
        const PLACEARG *g = &c->arg[i];
        const unsigned char *slot = base + (size_t)i * SLOT;
        size_t size = g->kind == A_DATA ? g->size : g->kind == A_STRING ? strlen((const char *)slot) + 1 : 0;
        if (g->kind != A_DATA && g->kind != A_STRING) continue;
        if (!(g->flags & (AF_VOLATILE | AF_PER_PLACE))) memcpy(left[p][i], slot, size);
        /* What is made anew each time: whether the call wrote it. */
        else if (g->flags & AF_VOLATILE) left[p][i][0] = memcmp(slot, given + (size_t)i * SLOT, size) != 0;
        /* Nothing is written past the data: the rest of its slot is
         * still zeros. */
        for (size_t at = size; at < SLOT; at++) {
            if (slot[at]) { fail(c, "wrote past its data", p, i); failed++; break; }
        }
    }
    /* A pointer into the place's own data is another one in each place: it
     * must be as it was given. */
    for (int k = 0; k < c->pokes; k++) {
        const PLACEPOKE *w = &c->poke[k];
        size_t at = (size_t)w->arg * SLOT + w->at;
        if (w->from != 2) continue;
        if (memcmp(base + at, given + at, sizeof(void *))) { fail(c, "changed a pointer", p, w->arg); failed++; }
        memset(left[p][w->arg] + w->at, 0, sizeof(void *));
    }
}

/* Whether the call answers NO_ERROR when it succeeds, not anything but 0:
 * DOSCALLS' calls, the spooler's enumerations and queries, and Warpine's own
 * but for those that give an icon or a number. */
static int answers_a_code(const PLACECALL *c)
{
    if (!c->pm) return 1;
    if (!strncmp(c->name, "Wrp", 3)) return strncmp(c->name, "WrpLoad", 7) && strcmp(c->name, "WrpQueryHostLocale") && strcmp(c->name, "WrpBuiltinWindowProc");
    return !strncmp(c->name, "Spl", 3) && strncmp(c->name, "SplQm", 5);
}

static void make(const PLACECALL *c)
{
    int before_failed = failed;
    for (int p = 0; p < PLACES; p++) turn(c, p);
    for (int p = 1; p < PLACES; p++) {
        if (c->result != R_VOLATILE && result[p] != result[0]) { fail(c, "another result", p, -1); failed++; continue; }
        for (int i = 0; i < c->argc; i++) {
            if (memcmp(left[p][i], left[0][i], MAX_DATA)) { fail(c, "other data", p, i); failed++; break; }
        }
    }
    made++;
    if (answers_a_code(c) ? result[0] == NO_ERROR : result[0] != 0) succeeded++;
    if (failed == before_failed) printf("ok   %s: 0x%llx at the three places\n", c->name, (unsigned long long)result[0]);
}

int main(int argc, char **argv)
{
    int pm = argc > 1 && !strcmp(argv[1], "pm");
    static const ULONG where[PLACES] = { 0, OBJ_ANY, WRP_OBJ_AREA };

    setvbuf(stdout, NULL, _IONBF, 0);
    for (int p = 0; p < PLACES; p++) {
        PVOID at = NULL;
        ULONG_PTR va;
        if (DosAllocMem(&at, BLOCK, PAG_COMMIT | PAG_READ | PAG_WRITE | where[p]) != NO_ERROR) {
            printf("skip the three places: no memory %s\n", place_name[p]);
            return 0;
        }
        va = (ULONG_PTR)at;
        /* Each block is where its place is (a host without memory past
         * 4 GB gives OBJ_ANY memory below it). */
        if ((p == 0) != (va < WINDOW_BASE) || (p == 2) != (va >= AREA_BASE)) {
            printf("skip the three places: memory %s is at 0x%llx\n", place_name[p], (unsigned long long)va);
            return 0;
        }
        block[p] = at;
    }
    if (pm) {
        if (!set_up_pm()) { printf("FAIL the window\n"); return 1; }
    } else {
        set_up_dos();
    }
    for (unsigned i = 0; i < sizeof calls / sizeof calls[0]; i++) {
        if (calls[i].pm == pm) make(&calls[i]);
    }
    if (!pm) clean_up_dos();
    printf("we_places: done, %d calls, %d succeeded, %d failed\n", made, succeeded, failed);
    return failed ? 1 : 0;
}
