/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * api_abuse.c - misuses every stable call and message (ADR-0244)
 *
 *   api_abuse single [MODULE|CALL...]    each call with right arguments, then
 *                                        with each wrong value in each argument
 *   api_abuse random SEED STEPS          calls in any order
 *   api_abuse threads SEED STEPS         the same from four threads, which share
 *                                        their handles
 *   api_abuse full SEED STEPS            the same, everything used up first
 *   api_abuse killed SEED ROUNDS         the same in a child that is killed
 *   api_abuse setup                      whether a killed one's names are free
 *   api_abuse witness MS                 a program beside it that does no wrong
 *   api_abuse nap N                      its child: does nothing, N * 20 ms
 *
 * After SEED and the number come the calls meant: the words BASE, CONSOLE,
 * SOCKETS, or a module's or a call's name; BASE without any. The same
 * sources make api_abuse_pm, whose calls are the Presentation Manager's (PM)
 * and its messages to windows (MESSAGES; `single PM` is without them).
 *
 * calls.inc has the calls and their arguments (from the SDK's headers),
 * messages.inc the messages, hints.inc what each needs to succeed, things.c makes the handles.
 * Each argument's data lies at the end of a page with a hole behind it, so
 * that a call going past its buffer meets a wrong address.
 *
 * What a wrong pointer does is the call's to say: an error, or an exception
 * in the program, which leaves the call by longjmp as a C++ program would.
 * This program fails when a call does not come back (`HANGS`), and when one
 * succeeds that was to read memory the program only reserved; that Warpine is
 * alive and its tables correct is the test's to see (tests/integration/abuse.rs).
 *
 * ABUSE.OUT has what it says, beside its standard output;
 * ABUSE.LOG holds the call each thread makes, written before it is made.
 */
#include "abuse.h"
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define F(name) (ABUSEFN)(void *)(name)

/* What it says goes to ABUSE.OUT too: in a text window the output is seen
 * by nobody, and a call may write between its lines. */
static HFILE report;

static void say(const char *format, ...)
{
    char text[400];
    ULONG n = 0, at = 0;
    va_list args;
    va_start(args, format);
    n = (ULONG)vsnprintf(text, sizeof text, format, args);
    va_end(args);
    if (n >= sizeof text) n = sizeof text - 1;
    fwrite(text, 1, n, stdout);
    if (report && !DosSetFilePtr(report, 0, FILE_END, &at)) DosWrite(report, text, n, &at);
}

static const CALL calls[] = {
#include "calls.inc"
#ifdef ABUSE_PM
#include "messages.inc"
#endif
};
#define CALLS ((int)(sizeof calls / sizeof calls[0]))

static const char *const module_names[M_COUNT] = {
    "DOSCALLS", "QUECALLS", "NLS", "MSG", "UCONV", "LIBUNI", "SESMGR", "WARPINE", "KBDCALLS", "VIOCALLS", "MOUCALLS",
    "SO32DLL", "TCP32DLL", "TCPIP32", "TCPIP64", "PMWIN", "PMGPI", "PMSHAPI", "PMSPL", "PMCTLS", "PMDRAG", "PMMERGE", "HELPMGR", "MESSAGES" };
static unsigned char wanted[M_COUNT];
static int at_random;                   /* the calls come in any order */
static char **named;                    /* the calls asked for by name */

/* The modules by the parts of Warpine they are: what the words BASE,
 * CONSOLE, SOCKETS and PM stand for. */
static const struct { const char *name; unsigned char first, last; } parts[] = {
    { "BASE", M_DOSCALLS, M_WARPINE }, { "CONSOLE", M_KBDCALLS, M_MOUCALLS }, { "SOCKETS", M_SO32DLL, M_TCPIP64 }, { "PM", M_PMWIN, M_HELPMGR } };

/* Asks for the calls that `words` name: parts, modules or calls. */
static void want(char **words)
{
    named = words;
    for (; *words; words++) {
        for (int m = 0; m < M_COUNT; m++) if (!strcmp(*words, module_names[m])) wanted[m] = 1;
        for (int p = 0; p < 4; p++) if (!strcmp(*words, parts[p].name)) memset(wanted + parts[p].first, 1, parts[p].last - parts[p].first + 1);
        /* The windows' program has those of Warpine's calls that are about
         * them, and sends messages among its calls. */
        if (!strcmp(*words, "PM")) wanted[M_WARPINE] = 1;
        if (!strcmp(*words, "PM") && at_random) wanted[M_MESSAGES] = 1;
    }
}

static int is_wanted(const CALL *c)
{
    if (wanted[c->module]) return 1;
    for (char **n = named; n && *n; n++) if (!strcmp(*n, c->name)) return 1;
    return 0;
}

/* ── What a call needs ─────────────────────────────────────────────── */

enum { O_VALUE = 1, O_TEXT, O_SIZE, O_WORD, O_THING, O_WORD_THING, O_INSIDE, O_BEFORE, O_POINTER, O_KEEP, O_DROP, O_SKIP, O_REQUEST };
enum { B_NONE, B_REWIND, B_POST, B_FIND, B_ELEMENT, B_FILES, B_RESULT, B_MUTEX, B_SUSPEND, B_MUX, B_DATAGRAM, B_QUIT, B_PATH, B_BRACKET, B_AREA, B_SEGMENT, B_SAVED, B_DOCUMENT, B_QUEUE };

typedef struct { unsigned char op, arg; unsigned short at; ULONG_PTR value; const char *text; } HINT_OP;
#define MAX_OPS 12
typedef struct { const char *name; HINT_OP op[MAX_OPS]; } HINT;

#define H(name, ...)   { #name, { __VA_ARGS__ } },
#define V(arg, v)      { O_VALUE, arg, 0, (ULONG_PTR)(v), NULL }        /* a value */
#define S(arg, t)      { O_TEXT, arg, 0, 0, t }                         /* a string */
#define Z(arg, n)      { O_SIZE, arg, 0, n, NULL }                      /* the size of its data */
#define W(arg, at, v)  { O_WORD, arg, at, (ULONG_PTR)(v), NULL }        /* a word in its data */
#define U(arg, t)      { O_THING, arg, 0, t, NULL }                     /* a handle of another kind */
#define WU(arg, at, t) { O_WORD_THING, arg, at, t, NULL }               /* a handle in its data */
#define N(arg, of, at) { O_INSIDE, arg, at, of, NULL }                  /* a pointer into another's data */
#define P(arg, at, t)  { O_POINTER, arg, at, 0, t }                     /* a pointer to a string in its data */
#define B(what)        { O_BEFORE, 0, 0, what, NULL }                   /* what is done first */
#define KEEP(arg)      { O_KEEP, arg, 0, 0, NULL }                      /* never wrong */
#define DROP           { O_DROP, 0, 0, 0, NULL }                      /* what it makes is ended at once */
#define REQUEST(arg)   { O_REQUEST, arg, 0, 0, NULL }                   /* its data is a request of asynchronous I/O */
#define SKIP(why)      { O_SKIP, 0, 0, 0, why }                         /* not made here */

static const HINT hints[] = {
#include "hints.inc"
};

static const HINT_OP *hint_of(const CALL *c)
{
    static const HINT_OP none[MAX_OPS];
    static const HINT_OP *found[CALLS];
    const HINT_OP *h = found[c - calls];
    if (h) return h;
    const char *name = c->name;
    if (!strncmp(name, "tcpip64_", 8)) name += 8;       /* SO32DLL's, for WE programs */
    if (!strncmp(name, "tcpip32_", 8)) name += 8;
    if (c->module == M_MESSAGES) name = strchr(name, '/') + 1;
    h = none;
    for (unsigned i = 0; i < sizeof hints / sizeof hints[0]; i++) {
        if (!strcmp(hints[i].name, name)) h = hints[i].op;
    }
    return found[c - calls] = h;
}

static const HINT_OP *has_op(const CALL *c, int op)
{
    const HINT_OP *h = hint_of(c);
    for (int k = 0; k < MAX_OPS && h[k].op; k++) if (h[k].op == op) return &h[k];
    return NULL;
}

/* ── Small things ──────────────────────────────────────────────────── */

ULONG now_ms(void)
{
    ULONG ms = 0;
    DosQuerySysInfo(QSV_MS_COUNT, QSV_MS_COUNT, &ms, sizeof ms);
    return ms ? ms : 1;
}

/* Numbers that a seed gives, the same everywhere (splitmix64). */
static ULONG any(THREAD *t, ULONG below)
{
    unsigned long long z = t->seed += 0x9E3779B97F4A7C15ULL;
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ULL;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBULL;
    return (ULONG)((z ^ (z >> 31)) >> 32) % below;
}

static HFILE log_file;
#define LOG_LINE 96

void fail(const char *what, const THREAD *t)
{
    say("FAIL %s: %s, argument %d, way %d, step %lu\n", t->making ? t->making : "?", what, t->which_arg, t->which_way, (unsigned long)t->step);
}

/* ── Things: those that are there, and those that were ─────────────── */

static void lock(THINGS *s) { while (__atomic_exchange_n(&s->lock, 1, __ATOMIC_ACQUIRE)) DosSleep(0); }
static void unlock(THINGS *s) { __atomic_store_n(&s->lock, 0, __ATOMIC_RELEASE); }

static void forget(THREAD *t, int kind, ULONG_PTR h);

/* One that is there, made when none is. */
ULONG_PTR thing(THREAD *t, int kind)
{
    THINGS *s = t->things;
    ULONG_PTR h = s->live[kind][0];
    if (kind == T_PROC) return (ULONG_PTR)nothing;
    if (h && (still_there(t, kind, h) || (forget(t, kind, h), h = s->live[kind][0]))) return h;
    h = make_thing(t, kind);
    lock(s);
    if (h && !s->live[kind][0]) s->live[kind][0] = h;
    unlock(s);
    return h;
}

static ULONG own_pid(void)
{
    PTIB tib = NULL;
    PPIB pib = NULL;
    DosGetInfoBlocks(&tib, &pib);
    return pib->pib_ulpid;
}

/* The keyboard's, the mouse's and the text screens' handles have 16 bits. */
static ULONG_PTR bits_of(int kind) { return kind == T_HKBD || kind == T_HMOU || kind == T_HVPS ? 0xFFFF : ~(ULONG_PTR)0; }

/* A call made one: kept while there is room. */
static void keep(THREAD *t, const CALL *c, int kind, ULONG_PTR h)
{
    THINGS *s = t->things;
    int i;
    if (!h) return;
    /* DosOpenQueue names the queue's owner: this program, not to be killed. */
    if (kind == T_PID && (ULONG)h == own_pid()) return;
    if (has_op(c, O_DROP)) { end_thing(t, kind, h); return; }
    /* TRUE, not a window: a dialog that ran and ended. */
    if (kind == T_HWND && !still_there(t, kind, h)) return;
    lock(s);
    for (i = 1; i < KEPT && s->live[kind][i]; i++) {}
    if (i < KEPT) s->live[kind][i] = h;
    unlock(s);
    if (i == KEPT) end_thing(t, kind, h);
}

/* A call ended one. */
static void forget(THREAD *t, int kind, ULONG_PTR h)
{
    THINGS *s = t->things;
    lock(s);
    for (int i = 0; i < KEPT; i++) {
        if (s->live[kind][i] != h) continue;
        s->live[kind][i] = 0;
        memmove(&s->gone[kind][1], &s->gone[kind][0], (KEPT - 1) * sizeof h);
        s->gone[kind][0] = h;
    }
    /* The first is the one calls are given. */
    if (!s->live[kind][0]) {
        for (int i = 1; i < KEPT; i++) {
            if (s->live[kind][i]) { s->live[kind][0] = s->live[kind][i]; s->live[kind][i] = 0; break; }
        }
    }
    unlock(s);
}

static int has(const char *name, const char *const *parts)
{
    for (; *parts; parts++) if (strstr(name, *parts)) return 1;
    return 0;
}

/* By their names: calls whose handles are new, and calls that end one. */
static int is_maker(const char *n)
{
    static const char *const parts[] = { "Create", "Open", "Load", "FindFirst", "StartTimer", "AsyncTimer", "Dup", "ExecPgm", "BeginEnum",
                                         "GetPS", "GetClipPS", "GetScreenPS", "CopyMetaFile", "FileDlg", "FontDlg", "DdeInitiate", "AllocString", "socket", "accept", NULL };
    return has(n, parts);
}

static int is_ender(const char *n)
{
    static const char *const parts[] = { "Close", "Destroy", "Delete", "Free", "ReleasePS", "Kill", "Stop", "EndEnum", "Terminate", "Unset",
                                         "soclose", "_close", NULL };
    return has(n, parts);
}

/* Kinds of things that are addresses in the program's memory. */
static int is_address(int kind) { return kind == T_MEMORY || kind == T_SHARED || (kind >= T_RECORD && kind <= T_NEWFIELD); }

static int is_socket_call(const CALL *c) { return c->module >= M_SO32DLL && c->module <= M_TCPIP64; }

static int gives_memory(const char *n)
{
    static const char *const parts[] = { "AllocMem", "SharedMem", "GetResource", NULL };
    return has(n, parts) && !strstr(n, "SubAlloc") && !strstr(n, "Give");
}

/* ── Arguments ─────────────────────────────────────────────────────── */

/* The size of data whose type does not say one. */
#define PLAIN_DATA 256

/* The arguments of the call being made. */
typedef struct {
    ULONG_PTR value[MAX_ARGS];
    ULONG_PTR high[MAX_ARGS];       /* a 64-bit value's upper half, 32-bit code */
    unsigned char *data[MAX_ARGS];
    ULONG size[MAX_ARGS];
    ULONG_PTR given[MAX_ARGS];      /* a handle, as it was before a wrong value */
    unsigned char wrong[MAX_ARGS], keep[MAX_ARGS], word[MAX_ARGS], thing[MAX_ARGS];
    HWND window;                    /* what a message is sent to */
    int posted;                     /* or only posted */
} ARGS;

/* Data of `size` bytes for argument `i`, zeroed, ending where its page does. */
static unsigned char *data(THREAD *t, int i, ULONG size)
{
    unsigned char *page = t->arena + (size_t)i * 2 * PAGE;
    memset(page, 0, PAGE);
    return page + PAGE - size;
}

static void before(THREAD *t, const CALL *c, int what)
{
    ULONG n = 0;
    (void)c;
    switch (what) {
    case B_REWIND:
        DosSetFilePtr((HFILE)thing(t, T_HFILE), 0, FILE_BEGIN, &n);
        DosProtectSetFilePtr((HFILE)thing(t, T_PFILE), 0, FILE_BEGIN, &n, (FHLOCK)thing(t, T_FHLOCK));
        break;
    case B_POST: DosPostEventSem((HEV)thing(t, T_HEV)); break;
    case B_MUTEX: DosRequestMutexSem((HMTX)thing(t, T_HMTX), 1); break;
    case B_ELEMENT: {
        static char element[4] = "abc";
        DosPurgeQueue((HQUEUE)thing(t, T_HQUEUE));
        DosWriteQueue((HQUEUE)thing(t, T_HQUEUE), 5, sizeof element, element, 0);
        break;
    }
    case B_SUSPEND: DosSuspendThread((TID)thing(t, T_TID)); break;
    case B_MUX: forget(t, T_HMUX, t->things->live[T_HMUX][0]); break;
    case B_FIND: forget(t, T_HDIR, t->things->live[T_HDIR][0]); break;
    case B_FILES: make_files(); break;
    case B_QUEUE: {
        /* An empty one: it takes four requests, and nobody collects. */
        ULONG_PTR q = t->things->live[T_HIOQ][0];
        if (q) { forget(t, T_HIOQ, q); end_thing(t, T_HIOQ, q); }
        break;
    }
    case B_RESULT: {
        /* A result to collect: a read of nothing. */
        WRPIOREQUEST r = { sizeof r, WRPIO_READ, 0, 0, NULL, 0, WRPIO_POSITION };
        WrpIoStart((HIOQ)thing(t, T_HIOQ), &r, 1, NULL);
        break;
    }
#ifdef ABUSE_PM
    /* What waits for messages gets the one that ends it. */
    case B_QUIT: WinPostQueueMsg(t->hmq, WM_QUIT, NULL, NULL); break;
    case B_PATH: {
        HPS hps = (HPS)thing(t, T_HPS);
        POINTL a = { 1, 1 }, b = { 9, 9 };
        GpiBeginPath(hps, 1);
        GpiMove(hps, &a);
        GpiLine(hps, &b);
        GpiEndPath(hps);
        break;
    }
    case B_BRACKET: GpiBeginPath((HPS)thing(t, T_HPS), 1); break;
    case B_AREA: GpiBeginArea((HPS)thing(t, T_HPS), BA_BOUNDARY); break;
    case B_SEGMENT: {
        HPS hps = (HPS)thing(t, T_HPS);
        POINTL b = { 9, 9 };
        GpiSetDrawingMode(hps, DM_RETAIN);
        GpiOpenSegment(hps, 1);
        GpiLine(hps, &b);
        if (strcmp(c->name, "GpiCloseSegment")) GpiCloseSegment(hps);
        break;
    }
    case B_SAVED: GpiSavePS((HPS)thing(t, T_HPS)); break;
    case B_DOCUMENT: SplQmStartDoc((HSPL)thing(t, T_HSPL), (PCSZ)"abused"); break;
#endif
    case B_DATAGRAM: send((int)thing(t, T_SOCKET), "datagram", 8, 0); break;
    default: break;
    }
}

/* A right request: one of the four kinds after the other, of a file's or a
 * socket's bytes. */
static void request(THREAD *t, WRPIOREQUEST *r)
{
    static const ULONG kinds[] = { WRPIO_READ, WRPIO_WRITE, WRPIO_RECV, WRPIO_SEND };
    ULONG op = kinds[t->calls % (sizeof kinds / sizeof kinds[0])];
    int is_file = op == WRPIO_READ || op == WRPIO_WRITE;
    r->cb = sizeof *r;
    r->ulOp = op;
    r->hHandle = (ULONG)thing(t, is_file ? T_IOFILE : T_SOCKET);
    r->cbBuffer = IO_BYTES;
    r->pBuffer = io_buffer;
    r->ulTag = t->calls;
    r->llOffset = is_file ? 0 : WRPIO_POSITION;
}

/* What the console call `c` needs done first: a pop-up or a lock to end,
 * the keyboard bound to the handle. `after` undoes what is left of it. */
static const char *const reads[] = { "KbdCharIn", "KbdStringIn", "KbdPeek", "KbdFlushBuffer", "KbdFreeFocus", NULL };
static void first(const CALL *c, const ARGS *a)
{
    USHORT at_once = 0;
    UCHAR locked;
    if (!strcmp(c->name, "VioEndPopUp")) VioPopUp(&at_once, 0);
    if (!strcmp(c->name, "VioScrUnLock")) VioScrLock(0, &locked, 0);
    if (has(c->name, reads)) KbdGetFocus(IO_NOWAIT, (HKBD)a->value[c->argc - 1]);
}

/* Every argument right, as far as the headers and the hints say. */
static void right(THREAD *t, const CALL *c, ARGS *a)
{
    const HINT_OP *h = hint_of(c);
    const char *text[MAX_ARGS] = { 0 };
    ULONG strings = 0;
    int i, k;

    memset(a, 0, sizeof *a);
    for (k = 0; k < MAX_OPS && h[k].op; k++) if (h[k].op == O_BEFORE) before(t, c, (int)h[k].value);
    if (c->module == M_MESSAGES) a->window = (HWND)thing(t, c->window);
    for (i = 0; i < c->argc; i++) a->size[i] = c->arg[i].size ? c->arg[i].size : PLAIN_DATA;
    for (k = 0; k < MAX_OPS && h[k].op; k++) {
        if (h[k].op == O_SIZE) a->size[h[k].arg] = (ULONG)h[k].value;
        if (h[k].op == O_TEXT) text[h[k].arg] = h[k].text;
    }
    for (i = 0; i < c->argc; i++) {
        const ARG *g = &c->arg[i];
        a->thing[i] = g->thing;
        switch (g->kind) {
        case K_SIZE: a->value[i] = i && a->data[i - 1] ? a->size[i - 1] : i + 1 < c->argc && c->arg[i + 1].kind >= K_INPUT ? a->size[i + 1] : 1; break;
        case K_TIME: a->value[i] = 1; break;
        case K_HANDLE:
            /* 0 is the screen, and the keyboard every program has. */
            a->value[i] = g->thing == T_HVIO || (g->thing == T_HKBD && strcmp(c->name, "KbdClose") && any(t, 2)) ? 0 : thing(t, g->thing);
            break;
        case K_FUNCTION: a->value[i] = (ULONG_PTR)nothing; break;
        case K_TEXT: case K_INPUT: case K_DATA: case K_HANDLE_OUT: case K_POINTER_OUT:
            if (g->kind == K_TEXT && !text[i]) text[i] = "abc";
            if (text[i]) {
                a->size[i] = (ULONG)strlen(text[i]) + 1;
                a->data[i] = data(t, i, a->size[i]);
                memcpy(a->data[i], text[i], a->size[i]);
            } else a->data[i] = data(t, i, a->size[i]);
            a->value[i] = (ULONG_PTR)a->data[i];
            break;
        default: a->value[i] = 0; break;
        }
    }
    for (k = 0; k < MAX_OPS && h[k].op; k++) {
        const HINT_OP *o = &h[k];
        ULONG_PTR v = o->value, address;
        ULONG w = (ULONG)v;
        i = o->arg;
        switch (o->op) {
        case O_VALUE: a->value[i] = v; a->data[i] = NULL; break;
        case O_THING: a->thing[i] = (unsigned char)v; a->value[i] = thing(t, (int)v); a->data[i] = NULL; break;
        case O_WORD_THING:
            address = thing(t, (int)v);
            if (is_address((int)v)) {
                if (a->data[i] && o->at + sizeof address <= a->size[i]) memcpy(a->data[i] + o->at, &address, sizeof address);
                break;
            }
            w = (ULONG)address; /* fall through */
        case O_WORD: if (a->data[i] && o->at + sizeof w <= a->size[i]) memcpy(a->data[i] + o->at, &w, sizeof w); break;
        case O_POINTER: {
            /* The string at the start of the argument's page. */
            char *s = (char *)(t->arena + (size_t)i * 2 * PAGE) + strings;
            strcpy(s, o->text);
            strings += (ULONG)strlen(o->text) + 1;
            memcpy(a->data[i] + o->at, &s, sizeof s);
            break;
        }
        case O_INSIDE: a->value[i] = (ULONG_PTR)a->data[v] + o->at; a->data[i] = NULL; break;
        case O_KEEP: a->keep[i] = 1; break;
        case O_REQUEST: {
            WRPIOREQUEST r;
            request(t, &r);
            memcpy(a->data[i], &r, sizeof r);
            break;
        }
        default: break;
        }
    }
    for (i = 0; i < c->argc; i++) a->given[i] = a->value[i];
    first(c, a);
}

/* Pointers that are wrong, made once. */
#define PTRS 24
static ULONG_PTR pointers[PTRS];
static int pointer_count;
static ULONG_PTR kept_blocks[2];         /* the blocks they are in: never given back */

/* Whether an address given back may be used: only where nothing else is
 * given it meanwhile, or the program would write over its own memory. */
static int stale_is_safe;

static void set_up_pointers(void)
{
    PVOID gone = NULL, freed = NULL, constant = NULL;
    int n = 0;
    DosAllocMem(&gone, 2 * PAGE, PAG_READ | PAG_WRITE);
    DosAllocMem(&freed, 2 * PAGE, PAG_COMMIT | PAG_READ | PAG_WRITE);
    DosAllocMem(&constant, PAGE, PAG_COMMIT | PAG_READ | PAG_WRITE);
    memset(constant, 'x', PAGE);
    DosSetMem(constant, PAGE, PAG_READ);
    DosFreeMem(freed);
    kept_blocks[0] = (ULONG_PTR)gone;
    kept_blocks[1] = (ULONG_PTR)constant;
    pointers[n++] = 0;
    pointers[n++] = 1;
    pointers[n++] = (ULONG_PTR)gone;                /* reserved, not committed */
    if (stale_is_safe) pointers[n++] = (ULONG_PTR)freed;
    pointers[n++] = (ULONG_PTR)constant;            /* read-only, a string without an end */
    pointers[n++] = (ULONG_PTR)constant + PAGE - 1;
    pointers[n++] = (ULONG_PTR)(void *)nothing;     /* code */
    pointers[n++] = 0x01000000;                     /* Warpine's entry points */
    pointers[n++] = 0x01800000;                     /* its own structures */
    pointers[n++] = 0x7FFFFFFF;
    pointers[n++] = 0x80000000UL;
    pointers[n++] = 0xFFFFF000UL;
    pointers[n++] = 0xFFFFFFFCUL;
    pointers[n++] = 0xFFFFFFFFUL;
#ifdef __x86_64__
    pointers[n++] = 0x100000000ULL;
    pointers[n++] = 0x100000000ULL + (ULONG_PTR)gone;       /* its lower half is an address */
    pointers[n++] = 0x7FFFFFFFF000ULL;
    pointers[n++] = 0x800000000000ULL;              /* not canonical */
    pointers[n++] = 0x8000000000000000ULL;
    pointers[n++] = 0xFFFFFFFFFFFFFFF8ULL;
#endif
    pointer_count = n;
}

/* The ways behind the pointers: its own data moved. */
enum { NEAR_END, NEAR_END3, UNALIGNED, NEAR_WAYS };

static const ULONG words[] = { 0, 1, 0x7FFFFFFF, 0x80000000, 0xFFFFFFFF, 0xFFFF };
#define WORDS ((int)(sizeof words / sizeof words[0]))
static const ULONG_PTR numbers[] = { 0, 1, 2, 3, 5, 0x7F, 0xFF, 0x100, 0x7FFF, 0xFFFF, 0x10000, 0x7FFFFFFF, 0x80000000UL, 0xFFFFFFFFUL };
#define NUMBERS ((int)(sizeof numbers / sizeof numbers[0]))
/* For each half of a message's parameter. */
static const USHORT halves[] = { 0, 1, 2, 0x7F, 0x7FFF, 0x8000, 0xFFFE, 0xFFFF };
#define HALVES ((int)(sizeof halves / sizeof halves[0]))
static const char *const texts[] = { "", "C:\\", "\\", ":", "..\\..\\..\\..\\X", "a:b*?<>|\"", "\x01\x7F\xFF\x81", "%s%n%lu", "\\SEM32\\", "\\QUEUES\\",
                                     "\\PIPE\\", "\\SHAREMEM\\", "C:\\NO\\SUCH\\PATH", "NUL", "CON", "COM1", "999999999999999999999" };
#define TEXTS ((int)(sizeof texts / sizeof texts[0]))
enum { T_LONG300 = 0, T_LONG4000, T_NO_END, LONG_TEXTS };
#define CHANGED_WORDS 24

/* In how many ways argument `i` can be wrong. */
static int ways(const CALL *c, const ARGS *a, int i)
{
    if (a->keep[i]) return 0;
    if (is_address(a->thing[i])) return pointer_count + 2;
    if (a->thing[i] && c->arg[i].kind != K_HANDLE_OUT) return 6 + KEPT;
    switch (c->arg[i].kind) {
    case K_VALUE: return NUMBERS;
    case K_SIZE: return NUMBERS + 3;
    case K_FLAGS: return 34;
    case K_TIME: return 3;
    case K_PAIR: return HALVES * 2;
    case K_WIDE: return NUMBERS * 2;
    case K_FUNCTION: return pointer_count;
    case K_TEXT: return pointer_count + NEAR_WAYS + TEXTS + LONG_TEXTS;
    case K_HANDLE_OUT: case K_POINTER_OUT: return pointer_count + NEAR_WAYS;
    default: {
        int n = (int)(a->size[i] / 4);
        if (!a->data[i]) return NUMBERS;
        return pointer_count + NEAR_WAYS + (n > CHANGED_WORDS ? CHANGED_WORDS : n) * WORDS;
    }
    }
}

/* Makes argument `i` wrong in way `w`. */
static void make_wrong(THREAD *t, const CALL *c, ARGS *a, int i, int w)
{
    a->wrong[i] = 1;
    if (is_address(a->thing[i])) {
        a->value[i] = w < pointer_count ? pointers[w] : a->value[i] + (w == pointer_count ? 4 : PAGE);
        /* These would be freed, and something else be given their place. */
        for (int k = 0; k < 2; k++) if ((ULONG)a->value[i] - (ULONG)kept_blocks[k] < 2 * PAGE) a->value[i] = 0;
        /* The program's own code is its to change: it would no longer run. */
        if (a->value[i] == (ULONG_PTR)(void *)nothing && strstr(c->name, "SetMem")) a->value[i] = 0;
        return;
    }
    if (a->thing[i] && c->arg[i].kind != K_HANDLE_OUT) {
        /* No small numbers: those are the program's own files and the
         * thread that watches. */
        static const ULONG_PTR never[4] = { 0xFFFFFFFFUL, 0x1234, 0x7FFF, 0x80010001UL };
        if (w < 4) a->value[i] = never[w];
        else if (w == 4) a->value[i] = a->thing[i] == T_PID || a->thing[i] == T_TID ? 0x7FFFFFFF : 0;
        else if (w == 5) a->value[i] = a->thing[i] == T_PID || a->thing[i] == T_TID ? 0x7FFE : thing(t, a->thing[i] == T_HEV ? T_HMTX : T_HEV);
        else a->value[i] = t->things->gone[a->thing[i]][w - 6];
        if (!a->value[i] && (a->thing[i] == T_PID || a->thing[i] == T_TID)) a->value[i] = 0x7FFFFFFE;
        return;
    }
    switch (c->arg[i].kind) {
    case K_VALUE: a->value[i] = numbers[w]; return;
    case K_SIZE: a->value[i] = w < NUMBERS ? numbers[w] : w == NUMBERS ? a->value[i] - 1 : w == NUMBERS + 1 ? a->value[i] + 1 : a->value[i] * 2; return;
    case K_FLAGS: a->value[i] = w < 32 ? a->value[i] ^ ((ULONG_PTR)1 << w) : w == 32 ? 0xFFFFFFFFUL : 0; return;
    case K_TIME: a->value[i] = w == 0 ? 0 : w == 1 ? 2 : 5; return;
    case K_PAIR:
        if (w < HALVES) a->value[i] = (a->value[i] & 0xFFFF0000UL) | halves[w];
        else a->value[i] = (a->value[i] & 0xFFFF) | (ULONG_PTR)halves[w - HALVES] << 16;
        return;
    case K_WIDE: if (w < NUMBERS) a->value[i] = numbers[w]; else a->high[i] = numbers[w - NUMBERS]; return;
    case K_FUNCTION: a->value[i] = pointers[w]; return;
    default: break;
    }
    if (!a->data[i]) { a->value[i] = numbers[w]; return; }
    if (w < pointer_count) { a->value[i] = pointers[w]; return; }
    w -= pointer_count;
    if (w < NEAR_WAYS) {
        unsigned char *end = a->data[i] + a->size[i];
        a->value[i] = (ULONG_PTR)(w == NEAR_END ? end - 1 : w == NEAR_END3 ? end - 3 : a->data[i] - 1);
        /* An address in it stays right, or is none at all: half of one
         * would name this program's own memory. */
        if (w == UNALIGNED) memmove(a->data[i] - 1, a->data[i], a->size[i]);
        else memset(end - (a->size[i] < 3 ? a->size[i] : 3), 0xFF, a->size[i] < 3 ? a->size[i] : 3);
        return;
    }
    w -= NEAR_WAYS;
    if (c->arg[i].kind == K_TEXT) {
        unsigned char *page = a->data[i] + a->size[i] - PAGE;
        if (w < TEXTS) {
            size_t n = strlen(texts[w]) + 1;
            a->value[i] = (ULONG_PTR)memcpy(page + PAGE - n, texts[w], n);
        } else {
            size_t n = w - TEXTS == T_LONG300 ? 300 : w - TEXTS == T_LONG4000 ? 4000 : PAGE;
            memset(page, 'A', PAGE);
            if (w - TEXTS != T_NO_END) page[PAGE - 1] = 0;
            a->value[i] = (ULONG_PTR)(page + PAGE - n);
        }
        return;
    }
    memcpy(a->data[i] + (w / WORDS) * 4, &words[w % WORDS], 4);
    a->word[i] = 1;
}

/* ── The call ──────────────────────────────────────────────────────── */

static void begin(THREAD *t, const CALL *c, int arg, int way)
{
    char line[LOG_LINE + 1];
    ULONG n = 0;
    t->making = c->name;
    t->which_arg = arg;
    t->which_way = way;
    t->step++;
    memset(line, ' ', sizeof line);
    n = (ULONG)snprintf(line, sizeof line, "tid %lu step %lu %s argument %d way %d", (unsigned long)t->tid, (unsigned long)t->step, c->name, arg, way);
    line[n < LOG_LINE ? n : LOG_LINE - 1] = ' ';
    line[LOG_LINE - 1] = '\n';
    if (log_file) {
        ULONG at = 0;
        DosSetFilePtr(log_file, (LONG)((t->tid % 16) * LOG_LINE), FILE_BEGIN, &at);
        DosWrite(log_file, line, LOG_LINE, &n);
    }
}

/* The calls that wait for what another thread may take from the socket. */
static const char *const socket_waits[] = { "accept", "recv", "readv", NULL };

/* Makes the call: whether it succeeded, as far as that shows. */
static int make(THREAD *t, const CALL *c, ARGS *a)
{
    ULONG_PTR w[MAX_WORDS] = { 0 };
    volatile ULONG_PTR rc = 0;
    int n = 0, i, ok;

    for (i = 0; i < c->argc; i++) {
        w[n++] = a->value[i];
#ifndef __x86_64__
        if (c->arg[i].kind == K_WIDE) w[n++] = a->high[i];
#endif
    }
    t->calls++;
    t->socket = is_socket_call(c) && has(c->name, socket_waits) ? a->value[0] : 0;
    t->since = now_ms();
    if (setjmp(t->back)) {
        t->since = 0;
        t->raised++;
        return -1;
    }
    t->guarded = 1;
#ifdef ABUSE_PM
    if (c->module == M_MESSAGES) rc = a->posted ? WinPostMsg(a->window, c->message, (MPARAM)w[0], (MPARAM)w[1]) : (ULONG_PTR)WinSendMsg(a->window, c->message, (MPARAM)w[0], (MPARAM)w[1]);
    else
#endif
    rc = c->fn(w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7], w[8], w[9], w[10], w[11], w[12], w[13], w[14], w[15]);
    t->guarded = 0;
    t->since = 0;
    t->answer = rc;
    ok = c->result == R_CODE ? (ULONG)rc == NO_ERROR : c->result == R_INDEX ? (SHORT)rc >= 0 : c->result == R_NONE ? 1 : (ULONG)rc != 0;
    if (is_socket_call(c) && c->result == R_VALUE) {
        static const char *const zero_is_none[] = { "inet_pton", "inet_aton", "inet_nsap_addr", "if_nametoindex", NULL };
        ok = strstr(c->name, "info") ? !rc : (ULONG)rc != 0xFFFFFFFFUL && (rc || !has(c->name, zero_is_none));
    }
#ifdef ABUSE_PM
    if (strstr(c->name, "MessageBox")) ok = (ULONG)rc != (ULONG)MBID_ERROR;
#endif
    if (c->module == M_MESSAGES && c->result == R_NONE) return 0;    /* (what it answers says nothing about that) */
    if (!ok) return 0;
    t->good++;
#ifdef ABUSE_PM
    /* A hook that is no function would end every later call. */
    if (!strcmp(c->name, "WinSetHook")) {
        WinReleaseHook((HAB)a->value[0], (HMQ)a->value[1], (LONG)a->value[2], (PFN)a->value[3], (HMODULE)a->value[4]);
    }
#endif
    if (is_ender(c->name)) {
        for (i = 0; i < c->argc; i++) if (a->thing[i] && c->arg[i].kind != K_HANDLE_OUT) forget(t, a->thing[i], a->value[i] & bits_of(a->thing[i]));
    }
    if (!strncmp(c->name, "DosProtectOpen", 14)) {
        /* A file and its lock: only the two together end it. */
        HFILE h = 0;
        FHLOCK l = 0;
        if (a->wrong[1] || a->wrong[8]) return 1;
        memcpy(&h, a->data[1], sizeof h);
        memcpy(&l, a->data[8], sizeof l);
        DosProtectClose(h, l);
        return 1;
    }
    if (is_maker(c->name)) {
        for (i = 0; i < c->argc; i++) {
            ULONG_PTR h = 0;
            if (c->arg[i].kind != K_HANDLE_OUT || a->wrong[i] || !a->data[i]) continue;
            memcpy(&h, a->data[i], a->size[i] < sizeof h ? a->size[i] : sizeof h);
            keep(t, c, c->arg[i].thing, h);
        }
        if (c->result == R_HANDLE) keep(t, c, c->thing, rc);
        if (is_socket_call(c) && has_op(c, O_DROP)) end_thing(t, T_SOCKET, rc);
    }
    if (strstr(c->name, "getaddrinfo") && a->data[3] && !a->wrong[3]) {
        struct addrinfo *found = NULL;
        memcpy(&found, a->data[3], sizeof found);
        freeaddrinfo(found);
    }
    if (gives_memory(c->name)) {
        for (i = 0; i < c->argc; i++) {
            PVOID p = NULL;
            if (a->wrong[i] || !a->data[i] || (c->arg[i].kind != K_POINTER_OUT && a->size[i] != sizeof p)) continue;
            memcpy(&p, a->data[i], sizeof p);
            if (strstr(c->name, "ThreadLocal")) DosFreeThreadLocalMemory((PULONG)p);
            else if (p) DosFreeMem(p);
            break;
        }
    }
    return 1;
}

/* This program's own files, and copies of them to set them back from. */
#define OWN_FILES 5
static HFILE own_files[OWN_FILES] = { 0, 1, 2 }, own_copies[OWN_FILES];

static void keep_own_files(void)
{
    own_files[3] = log_file;
    own_files[4] = report;
    for (int i = 0; i < OWN_FILES; i++) {
        own_copies[i] = 0xFFFFFFFFUL;
        DosDupHandle(own_files[i], &own_copies[i]);
    }
}

/* Others wait for the keyboard, and every other handle is refused it: the
 * bond to what KbdGetFocus may have bound ends. */
static void give_keyboard_back(THREAD *t)
{
    KbdFreeFocus(0);
    for (int i = 0; i < KEPT; i++) if (t->things->live[T_HKBD][i]) KbdFreeFocus((HKBD)t->things->live[T_HKBD][i]);
}

/* Whether several threads make calls. */
static int several;

/* What a call changes for every later one is set back. */
static void after(THREAD *t, const CALL *c)
{
    static const char *const places[] = { "SetCurrentDir", "SetDefaultDisk", NULL };
    if (has(c->name, places)) {
        DosSetDefaultDisk(3);
        DosSetCurrentDir((PCSZ)"\\");
    }
    if (!strcmp(c->name, "DosDupHandle")) {
        for (int i = 0; i < OWN_FILES; i++) { HFILE h = own_files[i]; DosDupHandle(own_copies[i], &h); }
    }
    if (strstr(c->name, "SetFileLocks")) {
        /* With the handle its locks go. */
        ULONG_PTR h = t->things->live[T_HFILE][0], p = t->things->live[T_PFILE][0];
        if (h) { end_thing(t, T_HFILE, h); forget(t, T_HFILE, h); }
        if (p) { end_thing(t, T_PFILE, p); forget(t, T_PFILE, p); }
    }
    if (is_socket_call(c)) {
        /* One that waits now, or is of no more use: a new one next time. */
        static const char *const changes[] = { "bind", "connect", "ioctl", "setsockopt", "shutdown", "cancel", "listen", NULL };
        static const unsigned char kinds[] = { T_SOCKET, T_LISTENER, T_FRESH };
        for (int i = 0; i < 3 && has(c->name, changes); i++) {
            ULONG_PTR s = t->things->live[kinds[i]][0];
            if (s) { end_thing(t, kinds[i], s); forget(t, kinds[i], s); }
        }
    }
#ifdef ABUSE_PM
    if (c->module >= M_PMWIN) {
        /* A window it changed goes; what waits for this thread is done. */
        static const char *const changes[] = { "Subclass", "SetWindow", "SetParent", "SetOwner", "SetCapture", "EnableWindow", "LockWindowUpdate",
                                               "DestroyMsgQueue", "Terminate", "SetFocus", NULL };
        t->since = now_ms();
        if (!setjmp(t->back)) {
            t->guarded = 1;
            if (has(c->name, changes)) {
                WinLockWindowUpdate(HWND_DESKTOP, NULLHANDLE);
                WinSetCapture(HWND_DESKTOP, NULLHANDLE);
                for (int kind = T_FRAME; kind; kind = kind == T_FRAME ? T_HWND : 0) {
                    ULONG_PTR h = t->things->live[kind][0];
                    if (h) { forget(t, kind, h); end_thing(t, kind, h); }
                }
            }
            /* A window goes with what the message made of it. Some stay for
             * more: among random ones, and where any window gets it. */
            int stays = strstr(c->name, "_QUERY") || (at_random || strstr(c->name, "/WM_") ? t->step % 4 : 0);
            if (c->module == M_MESSAGES && c->window != T_HELP && c->window != T_IMWINDOW && !stays) {
                ULONG_PTR h = t->things->live[c->window][0];
                if (h) { forget(t, c->window, h); end_thing(t, c->window, h); }
            }
            /* The others wait for the clipboard: open for one call more. */
            if (t->clipboard) WinCloseClipbrd(t->hab);
            t->clipboard = several && !t->clipboard && !strcmp(c->name, "WinOpenClipbrd");
            end_waiting(t);
            pump(t);
            t->guarded = 0;
        } else t->raised++;
        t->since = 0;
    }
#endif
    if (strstr(c->name, "PopUp")) VioEndPopUp(0);
    if (!strcmp(c->name, "VioScrLock") || !strcmp(c->name, "VioScrUnLock")) VioScrUnLock(0);
    if (!strcmp(c->name, "KbdGetFocus") || has(c->name, reads)) give_keyboard_back(t);
    if (!strcmp(c->name, "DosSuspendThread")) {
        for (int i = 0; i < KEPT; i++) if (t->things->live[T_TID][i]) while (DosResumeThread((TID)t->things->live[T_TID][i]) == NO_ERROR) {}
    }
    if (!strcmp(c->name, "DosSetExtLIBPATH")) { DosSetExtLIBPATH((PCSZ)"", 1); DosSetExtLIBPATH((PCSZ)"", 2); }
}

static const char *skipped(const CALL *c)
{
    const HINT_OP *o = has_op(c, O_SKIP);
    return o ? o->text : NULL;
}

/* ── The threads ───────────────────────────────────────────────────── */

#define MAX_THREADS 8
static THREAD *threads[MAX_THREADS];
#define HANG_MS 10000
/* Threads share their sockets: one may let a socket wait just before another
 * accepts on it or reads from it. Such a wait is right, and ends with the
 * socket; the report says so. */
#define SOCKET_WAIT_MS 3000

static THREAD *of_tid(ULONG tid)
{
    for (int i = 0; i < MAX_THREADS; i++) if (threads[i] && threads[i]->tid == tid) return threads[i];
    return NULL;
}

static ULONG own_tid(void)
{
    PTIB tib = NULL;
    PPIB pib = NULL;
    DosGetInfoBlocks(&tib, &pib);
    return tib->tib_ptib2->tib2_ultid;
}

/* An exception in a call: out of it, to the next. */
static ULONG APIENTRY caught(PEXCEPTIONREPORTRECORD r, PEXCEPTIONREGISTRATIONRECORD reg, PCONTEXTRECORD c, PVOID d)
{
    THREAD *t;
    (void)reg; (void)c; (void)d;
    if (r->fHandlerFlags & (EH_UNWINDING | EH_EXIT_UNWIND)) return XCPT_CONTINUE_SEARCH;
    /* Signals and the end of the process (0xC001xxxx) are no call's. */
    if ((r->ExceptionNum & 0xFFFF0000UL) != XCPT_FATAL_EXCEPTION) return XCPT_CONTINUE_SEARCH;
    t = of_tid(own_tid());
    if (!t || !t->guarded) {
        say("FAIL exception 0x%08lX at %p outside a call, after %s, argument %d, way %d\n", (unsigned long)r->ExceptionNum, r->ExceptionAddress,
               t && t->making ? t->making : "?", t ? t->which_arg : 0, t ? t->which_way : 0);
        return XCPT_CONTINUE_SEARCH;
    }
    t->guarded = 0;
    longjmp(t->back, 1);
}

static volatile int over;

/* Watches the others: a call that does not come back is a failure. */
static VOID APIENTRY watch(ULONG_PTR unused)
{
    (void)unused;
    while (!over) {
        ULONG now = now_ms();
        for (int i = 0; i < MAX_THREADS; i++) {
            THREAD *t = threads[i];
            ULONG since = t ? t->since : 0;
            if (since && t->socket && (LONG)(now - since) >= SOCKET_WAIT_MS) {
                ULONG_PTR s = t->socket;
                t->socket = 0;
                say("%s waits on a socket of several threads: the socket ends\n", t->making ? t->making : "?");
                end_thing(t, T_SOCKET, s);
            }
            if (!since || (LONG)(now - since) < HANG_MS) continue;
            fail("HANGS", t);
            DosExit(EXIT_PROCESS, 3);
        }
        DosSleep(100);
    }
}

static THREAD *new_thread(THINGS *things, unsigned long long seed)
{
    THREAD *t = calloc(1, sizeof *t);
    PVOID arena = NULL;
    if (!t || DosAllocMem(&arena, MAX_ARGS * 2 * PAGE, PAG_READ | PAG_WRITE)) return NULL;
    for (int i = 0; i < MAX_ARGS; i++) DosSetMem((unsigned char *)arena + i * 2 * PAGE, PAGE, PAG_COMMIT | PAG_READ | PAG_WRITE);
    t->arena = arena;
    t->things = things;
    t->seed = seed;
    return t;
}

/* ── The ways to run ───────────────────────────────────────────────── */

/* Whether the call was to read `a`'s argument `i` from memory the program
 * has only reserved. (A block given back may be another's by now.) */
static int reads_no_memory(const CALL *c, const ARGS *a, int i)
{
    return (c->arg[i].kind == K_INPUT || c->arg[i].kind == K_TEXT) && a->value[i] == kept_blocks[0];
}

/* Calls that may answer as if they had read it all the same. */
static const char *const no_error_for_it[] = {
    "DevOpenDC",                                        /* the token has no use */
    "DevPostDeviceModes",                               /* DPDM_ERROR is not 0 */
    "WinQuerySessionTitle", "WinQueryTaskTitle",        /* the title is an answer, and so is their error code */
    "WinCreateWindow",                                  /* the name is what its class makes of it */
    "WinNextChar", "WinPrevChar",                       /* the same address, and an error recorded */
    "herror",                                           /* it gives nothing back */
    "UniStrcoll", "UniStrftime", "UniStrlen", "UniStrxfrm",     /* no error on their pages */
    NULL };

static void single(THREAD *t, const CALL *c)
{
    ARGS a;
    ULONG calls0 = t->calls, good0 = t->good, raised0 = t->raised;
    const char *why = skipped(c);
    ULONG_PTR answer;
    int ok;

    if (why) { say("not made %s: %s\n", c->name, why); return; }
    right(t, c, &a);
    begin(t, c, -1, 0);
    ok = make(t, c, &a);
    answer = t->answer;
    after(t, c);
    for (int i = 0; i < c->argc; i++) {
        int n;
        right(t, c, &a);
        n = ways(c, &a, i);
        for (int w = 0; w < n; w++) {
            if (w) right(t, c, &a);
            make_wrong(t, c, &a, i, w);
            begin(t, c, i, w);
            if (make(t, c, &a) > 0 && reads_no_memory(c, &a, i) && !has(c->name, no_error_for_it)) {
                fail("succeeds without the memory it reads", t);
            }
            after(t, c);
        }
    }
    say("ok   %s.%s: right %s (0x%llX), %lu ways, %lu succeed, %lu raise\n", module_names[c->module], c->name,
           ok > 0 ? "succeeds" : ok ? "raises" : "fails", (unsigned long long)answer,
           (unsigned long)(t->calls - calls0 - 1), (unsigned long)(t->good - good0), (unsigned long)(t->raised - raised0));
}

static void random_calls(THREAD *t, ULONG steps)
{
    ARGS a;
    while (steps--) {
        const CALL *c;
        ULONG n;
        do c = &calls[any(t, CALLS)]; while (!is_wanted(c) || skipped(c));
        /* What it needs may be made beside a window whose procedure an
         * earlier call spoiled, and which could not be ended for it. */
        if (setjmp(t->back)) { t->raised++; continue; }
        t->guarded = 1;
        right(t, c, &a);
        t->guarded = 0;
        a.posted = c->module == M_MESSAGES && !any(t, 4);
        n = any(t, 5);              /* none wrong, or one, or two */
        begin(t, c, -1, 0);
        for (n = n < 2 ? 0 : n < 4 ? 1 : 2; n && c->argc; n--) {
            int i = (int)any(t, c->argc), k = ways(c, &a, i);
            if (!k || a.wrong[i]) continue;
            k = (int)any(t, (ULONG)k);
            make_wrong(t, c, &a, i, k);
            t->which_arg = i;
            t->which_way = k;
        }
        make(t, c, &a);
        after(t, c);
    }
}

/* One of several threads. */
static ULONG steps_each;

static VOID APIENTRY one_of_them(ULONG_PTR which)
{
    EXCEPTIONREGISTRATIONRECORD rec;
    THREAD *t = threads[which];
    t->tid = own_tid();
    rec.ExceptionHandler = (ERR)caught;
    DosSetExceptionHandler(&rec);
    start_pm(t);
    random_calls(t, steps_each);
    end_pm(t);
    DosUnsetExceptionHandler(&rec);
}

#define TOGETHER 4

static int from_threads(THREAD *t, ULONG steps)
{
    TID tid[TOGETHER] = { 0 }, watcher = 0;
    steps_each = steps / TOGETHER;
    several = 1;
    /* The first place is the main thread's, which only waits. */
    for (int i = 1; i <= TOGETHER; i++) {
        threads[i] = new_thread(t->things, t->seed + (ULONG)i);
        if (!threads[i]) return 0;
    }
    if (DosCreateThread(&watcher, watch, 0, CREATE_READY, 0x8000)) return 0;
    for (int i = 1; i <= TOGETHER; i++) if (DosCreateThread(&tid[i - 1], one_of_them, (ULONG_PTR)i, CREATE_READY, 0x20000)) return 0;
    for (int i = 0; i < TOGETHER; i++) DosWaitThread(&tid[i], DCWW_WAIT);
    over = 1;
    DosWaitThread(&watcher, DCWW_WAIT);
    for (int i = 1; i <= TOGETHER; i++) {
        t->calls += threads[i]->calls;
        t->good += threads[i]->good;
        t->raised += threads[i]->raised;
    }
    return 1;
}

/* Uses up what there is: until a call fails, or as many as say it never will. */
static void use_up(void)
{
    ULONG events = 0, mutexes = 0, queues = 0, pipes = 0, sockets = 0, files = 0, blocks = 0, action = 0, size;
    HFILE h = 0;
    HEV e = 0;
    HMTX m = 0;
    HQUEUE q = 0;
    PVOID p = NULL;
    char name[40];
    while (events < 70000 && !DosCreateEventSem(NULL, &e, events & 1 ? DC_SEM_SHARED : 0, FALSE)) events++;
    while (mutexes < 70000 && !DosCreateMutexSem(NULL, &m, 0, FALSE)) mutexes++;
    for (; queues < 5000; queues++) {
        snprintf(name, sizeof name, "\\QUEUES\\FULL%lu", (unsigned long)queues);
        if (DosCreateQueue(&q, QUE_FIFO, (PCSZ)name)) break;
    }
    while (files < 5000 && !DosOpen((PCSZ)THE_FILE, &h, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
                                    OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL)) files++;
#ifndef ABUSE_PM
    if (wanted[M_SO32DLL]) while (sockets < 5000 && socket(AF_INET, SOCK_DGRAM, 0) >= 0) sockets++;
#endif
    for (; pipes < 5000; pipes++) {
        snprintf(name, sizeof name, "\\PIPE\\FULL%lu", (unsigned long)pipes);
        if (DosCreateNPipe((PCSZ)name, &h, NP_ACCESS_DUPLEX, NP_NOWAIT | 1, 256, 256, 0)) break;
    }
    /* Reserved only: the addresses run out, not the host's memory. */
    for (size = 0x10000000; size >= PAGE; size >>= 1) while (blocks < 20000 && !DosAllocMem(&p, size, PAG_READ | PAG_WRITE)) blocks++;
    say("used up: %lu event and %lu mutex semaphores, %lu queues, %lu pipes, %lu sockets, %lu files, %lu blocks\n",
        (unsigned long)events, (unsigned long)mutexes, (unsigned long)queues, (unsigned long)pipes, (unsigned long)sockets, (unsigned long)files, (unsigned long)blocks);
}

/* This program in another way, as a child: its process id. */
static PID child(ULONG flag, const char *arguments, RESULTCODES *codes)
{
    char line[120];
    size_t n = sizeof SELF;
    memset(line, 0, sizeof line);
    memcpy(line, SELF, n);
    strcpy(line + n, arguments);
    memset(codes, 0, sizeof *codes);
    return DosExecPgm(NULL, 0, flag, (PCSZ)line, NULL, codes, (PCSZ)SELF) ? 0 : codes->codeTerminate ? (PID)codes->codeTerminate : 1;
}

static int killed(THREAD *t, ULONG rounds, char **words)
{
    RESULTCODES codes;
    for (ULONG i = 0; i < rounds; i++) {
        char arguments[80];
        PID pid, which = 0;
        ULONG rc, ms = 20 + any(t, 400);
        snprintf(arguments, sizeof arguments, "%s %lu 1000000 %s", any(t, 2) ? "random" : "threads", (unsigned long)any(t, 1000000), words[0]);
        pid = child(EXEC_ASYNCRESULT, arguments, &codes);
        if (!pid) { say("FAIL starting \"%s\"\n", arguments); return 0; }
        DosSleep(ms);
        rc = DosKillProcess(DKP_PROCESSTREE, pid);
        if (rc && rc != ERROR_ZOMBIE_PROCESS) { say("FAIL killing \"%s\" after %lu ms: %lu\n", arguments, (unsigned long)ms, (unsigned long)rc); return 0; }
        rc = DosWaitChild(DCWA_PROCESS, DCWW_WAIT, &codes, &which, pid);
        if (rc) { say("FAIL waiting for \"%s\": %lu\n", arguments, (unsigned long)rc); return 0; }
        /* The names it had are free, whenever it ended. */
        if (!child(EXEC_SYNC, "setup", &codes) || codes.codeTerminate || codes.codeResult) {
            say("FAIL \"%s\", killed after %lu ms, left its names\n", arguments, (unsigned long)ms);
            return 0;
        }
        t->calls++;
    }
    return 1;
}

int main(int argc, char **argv)
{
    EXCEPTIONREGISTRATIONRECORD rec;
    static THINGS things;
    THREAD *t;
    ULONG action = 0, steps = argc > 3 ? strtoul(argv[3], NULL, 0) : 1000;
    const char *mode = argc > 1 ? argv[1] : "nap";
#ifdef ABUSE_PM
    static char *base[] = { "PM", NULL };
#else
    static char *base[] = { "BASE", NULL };
#endif
    char **words = argv + (strcmp(mode, "single") ? 4 : 2);
    if (words >= argv + argc) words = base;
    int ok = 1;

    setvbuf(stdout, NULL, _IONBF, 0);
    if (!strcmp(mode, "nap")) {
        for (int n = argc > 2 ? atoi(argv[2]) : 1; n > 0; n--) DosSleep(20);
        return 0;
    }
    if (!strcmp(mode, "witness")) return witness(argc > 2 ? strtoul(argv[2], NULL, 0) : 1000);
    if (!strcmp(mode, "setup")) return !set_up_things();
    DosOpen((PCSZ)"ABUSE.OUT", &report, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_OPEN_IF_EXISTS,
            OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL);
    t = new_thread(&things, strcmp(mode, "single") && argc > 2 ? strtoull(argv[2], NULL, 0) : 1);
    if (!t) { say("FAIL no memory\n"); return 1; }
    if (!strcmp(mode, "killed")) {
        if (!killed(t, steps, words)) return 1;
        say("api_abuse: killed done, %lu rounds\n", (unsigned long)t->calls);
        return 0;
    }

    /* A bad program or drive is told by an error, not in a window. */
    DosError(FERR_DISABLEHARDERR | FERR_DISABLEEXCEPTION);
    at_random = strcmp(mode, "single");
    want(words);
    DosOpen((PCSZ)"ABUSE.LOG", &log_file, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
            OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL);
    keep_own_files();
    if (!set_up_things()) { say("FAIL setting up\n"); return 1; }
    stale_is_safe = !strcmp(mode, "single");
    set_up_pointers();
    t->tid = own_tid();
    threads[0] = t;
    rec.ExceptionHandler = (ERR)caught;
    DosSetExceptionHandler(&rec);

    start_pm(t);

    /* (Without a thread that watches, so that Warpine's debug builds see
     * that no other one runs, and hold a call that failed to its word.) */
    if (!strcmp(mode, "single")) {
        for (int i = 0; i < CALLS; i++) if (is_wanted(&calls[i])) single(t, &calls[i]);
    } else if (!strcmp(mode, "random")) random_calls(t, steps);
    else if (!strcmp(mode, "threads")) ok = from_threads(t, steps);
    else if (!strcmp(mode, "full")) { use_up(); random_calls(t, steps); }
    else { say("FAIL no such mode: %s\n", mode); return 1; }

    end_pm(t);
    DosUnsetExceptionHandler(&rec);
    if (!ok) { say("FAIL %s: no threads\n", mode); return 1; }
    say("api_abuse: %s done, %lu calls, %lu succeed, %lu raise\n", mode, (unsigned long)t->calls, (unsigned long)t->good, (unsigned long)t->raised);
    return 0;
}
