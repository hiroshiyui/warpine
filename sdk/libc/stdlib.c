/* SPDX-License-Identifier: GPL-3.0-or-later */
/* stdlib.c - Warpine's small C runtime (ADR-0096): process exit, the
 * environment, number conversions, sorting, rand and the runtime's lock. */
#define INCL_DOSPROCESS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdlib.h>
#include <string.h>
#include <ctype.h>
#include <errno.h>
#include <limits.h>
#include <stdio.h>

#include "libc_internal.h"

char *__libc_env;

/* ── What each thread has of its own: errno ─────────────────────────── */
#if defined(__x86_64__)
/* A WE program's compiler makes thread-local variables (ADR-0248). */
static _Thread_local int errno_value;

int *__errno_location(void) { return &errno_value; }

/* The stack protector's value (-fstack-protector-strong), which GCC reads
 * at %fs:0x28, where Warpine puts one for the process, and clang here. */
unsigned long __stack_chk_guard;
void __stack_chk_fail(void);

__attribute__((no_stack_protector))
void __libc_init_threads(void)
{
    __asm__ volatile("movq %%fs:0x28, %0" : "=r"(__stack_chk_guard));
}
#else
#define TLS_ERRNO      0
#define TLS_WORDS      1
static ULONG *tls_words;
static int errno_before_init;

void __libc_init_threads(void)
{
    PULONG words;
    if (DosAllocThreadLocalMemory(TLS_WORDS, &words) == NO_ERROR) tls_words = words;
}

int *__errno_location(void)
{
    return tls_words ? (int *)&tls_words[TLS_ERRNO] : &errno_before_init;
}
#endif

/* The C++ runtime's part of a thread's memory, a pointer and a count
 * (ADR-0107): in Warpine's runtime block, which every module of the process shares, so an exception thrown
 * in one module and caught in another is counted once. Its address is the
 * same on every thread. */
static ULONG *runtime_block;
static ULONG cxx_fallback[2 * sizeof(PVOID) / sizeof(ULONG)];

void *__libc_cxx_globals(void)
{
    if (!runtime_block) {
        PULONG block;
        if (WrpQueryRuntimeBlock(&block) != NO_ERROR) return cxx_fallback;
        runtime_block = block;
    }
    return &runtime_block[WRP_RUNTIME_CXX_WORD];
}

/* ── The runtime's lock ─────────────────────────────────────────────── */
/* Whether thread `tid` will not run again: it has ended, or the exit list
 * runs, which stopped it. A change of priority that is none asks it, and
 * an id is not given twice. */
static int has_ended(unsigned long tid)
{
    return DosSetPriority(PRTYS_THREAD, PRTYC_NOCHANGE, 0, tid) == ERROR_INVALID_THREADID;
}

/* A moment for the other threads. In a critical section they stand still,
 * the lock's owner among them, which would be waited for for ever: the
 * section is left for that moment, as often as it was entered. */
static void let_others_run(void)
{
    int entered = 0;
    while (DosExitCritSec() == NO_ERROR) entered++;
    DosSleep(1);
    while (entered-- > 0) DosEnterCritSec();
}

void __libc_lock(libc_lock *l)
{
    const unsigned long self = __libc_thread_id();
    for (int tries = 0;; tries++) {
        unsigned long owner = 0;
        if (__atomic_compare_exchange_n(&l->owner, &owner, self, 0, __ATOMIC_ACQUIRE, __ATOMIC_RELAXED)) return;
        if (tries < 100) { DosSleep(0); continue; }
        /* A stream's may be held for long, by a read from the keyboard: a
         * wait that leaves the processor alone. Or for ever, by a thread
         * that was killed in a call. */
        if (has_ended(owner) && __atomic_compare_exchange_n(&l->owner, &owner, self, 0, __ATOMIC_ACQUIRE, __ATOMIC_RELAXED)) return;
        let_others_run();
    }
}

void __libc_unlock(libc_lock *l)
{
    __atomic_store_n(&l->owner, 0, __ATOMIC_RELEASE);
}

/* Read from the thread's information block, as FS gives it: no call of
 * Warpine's, since every use of a stream asks. */
unsigned long __libc_thread_id(void)
{
    PTIB tib;
#if defined(__x86_64__)
    __asm__("movq %%fs:8, %0" : "=r"(tib));
    return tib->tib_ptib2->tib2_ultid;
#else
    PTIB2 tib2;
    (void)tib;
    __asm__("movl %%fs:%c1, %0" : "=r"(tib2) : "i"(offsetof(TIB, tib_ptib2)));
    return tib2->tib2_ultid;
#endif
}

int __libc_errno_of(unsigned long rc)
{
    switch (rc) {
    case NO_ERROR:                  return 0;
    case ERROR_FILE_NOT_FOUND:
    case ERROR_PATH_NOT_FOUND:
    case ERROR_INVALID_DRIVE:       return ENOENT;
    case ERROR_TOO_MANY_OPEN_FILES: return EMFILE;
    case ERROR_ACCESS_DENIED:
    case ERROR_SHARING_VIOLATION:
    case ERROR_LOCK_VIOLATION:      return EACCES;
    case ERROR_INVALID_HANDLE:      return EBADF;
    case ERROR_NOT_ENOUGH_MEMORY:   return ENOMEM;
    case ERROR_FILE_EXISTS:
    case ERROR_OPEN_FAILED:
    case ERROR_ALREADY_EXISTS:      return EEXIST;
    case ERROR_DISK_FULL:           return ENOSPC;
    case ERROR_BROKEN_PIPE:         return EPIPE;
    case ERROR_SEEK_ON_DEVICE:      return ESPIPE;
    case ERROR_FILENAME_EXCED_RANGE: return ENAMETOOLONG;
    case ERROR_WRITE_PROTECT:       return EROFS;
    case ERROR_NOT_SAME_DEVICE:     return EXDEV;
    case ERROR_CURRENT_DIRECTORY:
    case ERROR_PIPE_BUSY:           return EBUSY;
    case ERROR_BAD_FORMAT:
    case ERROR_BAD_EXE_FORMAT:
    case ERROR_INVALID_EXE_SIGNATURE: return ENOEXEC;
    case ERROR_INTERRUPT:           return EINTR;
    case ERROR_NEGATIVE_SEEK:
    case ERROR_CIRCULARITY_REQUESTED:
    case ERROR_INVALID_PARAMETER:
    case ERROR_INVALID_NAME:        return EINVAL;
    default:                        return EIO;
    }
}

/* ── Exit ───────────────────────────────────────────────────────────── */
/* atexit functions and C++ destructors registered by __cxa_atexit, run in
 * reverse order of registration: by exit() all of them, by a DLL's
 * termination (__cxa_finalize with its __dso_handle) the DLL's own. */
struct exit_fn {
    void (*fn)(void *);   /* NULL: a place of first_fns that is free */
    void *arg;
    void *dso;
    int   plain;          /* an atexit function: called with no argument */
    struct exit_fn *older;
};
static struct exit_fn *exit_fns;      /* the newest */
/* The 32 that C99 7.20.4.2 promises need no memory. */
#define FIRST_FNS 32
static struct exit_fn first_fns[FIRST_FNS];
static libc_lock exit_lock;

static int add_exit_fn(void (*fn)(void *), void *arg, void *dso, int plain)
{
    struct exit_fn *e = NULL;
    __libc_lock(&exit_lock);
    for (int i = 0; i < FIRST_FNS && !e; i++)
        if (!first_fns[i].fn) { e = &first_fns[i]; e->fn = fn; }
    __libc_unlock(&exit_lock);
    if (!e && !(e = malloc(sizeof *e))) return -1;
    __libc_lock(&exit_lock);
    *e = (struct exit_fn){ fn, arg, dso, plain, exit_fns };
    exit_fns = e;
    __libc_unlock(&exit_lock);
    return 0;
}

static int is_first_fn(const struct exit_fn *e) { return e >= first_fns && e < first_fns + FIRST_FNS; }

int atexit(void (*fn)(void))
{
    return add_exit_fn((void (*)(void *))fn, NULL, NULL, 1);
}

int __cxa_atexit(void (*fn)(void *), void *arg, void *dso)
{
    return add_exit_fn(fn, arg, dso, 0);
}

/* Run (newest first) the functions registered for `dso`, or all of them
 * for NULL; each runs once, and may register more. */
void __cxa_finalize(void *dso)
{
    for (;;) {
        __libc_lock(&exit_lock);
        struct exit_fn **at = &exit_fns;
        while (*at && dso && (*at)->dso != dso) at = &(*at)->older;
        struct exit_fn *found = *at, e;
        if (found) {
            e = *found;
            *at = e.older;
            if (is_first_fn(found)) found->fn = NULL;
        }
        __libc_unlock(&exit_lock);
        if (!found) return;
        if (!is_first_fn(found)) free(found);
        if (e.plain) ((void (*)(void))e.fn)(); else e.fn(e.arg);
    }
}

#if defined(__x86_64__)
/* The calling thread's C++ thread_local objects of this module, the newest
 * first (ADR-0248). They are destroyed when it ends, by Warpine's call of
 * end_thread; by exit() and the DLL's termination before the static ones. */
struct thread_object {
    void (*destroy)(void *);
    void *object;
    struct thread_object *older;
};
static _Thread_local struct thread_object *thread_objects;
static _Thread_local char told_warpine;

void __libc_end_thread(void)
{
    struct thread_object *o;
    while ((o = thread_objects) != NULL) {      /* one may make another */
        thread_objects = o->older;
        o->destroy(o->object);
        free(o);
    }
}

static VOID APIENTRY end_thread(PVOID arg)
{
    (void)arg;
    told_warpine = 0;
    __libc_end_thread();
}

/* The C++ ABI's way to register one: what the compiler calls when it has
 * made a thread_local object. A failure ends the program, since the
 * compilers do not look at the result. */
int __cxa_thread_atexit(void (*destroy)(void *), void *object, void *dso)
{
    (void)dso;                  /* this runtime is the module's own */
    struct thread_object *o = malloc(sizeof *o);
    if (!o || (!told_warpine && WrpAtThreadEnd(end_thread, NULL) != NO_ERROR)) abort();
    told_warpine = 1;
    *o = (struct thread_object){ destroy, object, thread_objects };
    thread_objects = o;
    return 0;
}
#else
void __libc_end_thread(void) { }
#endif

typedef void (*fini_fn)(void);
extern fini_fn __fini_array_start[], __fini_array_end[];

void exit(int status)
{
    __libc_end_thread();
    __cxa_finalize(NULL);
    for (fini_fn *f = __fini_array_end; f > __fini_array_start; ) (*--f)();
    __libc_close_streams();
    DosExit(EXIT_PROCESS, (ULONG)status);
}

void _Exit(int status)
{
    DosExit(EXIT_PROCESS, (ULONG)status);
}

/* The exit code OS/2 C runtimes use for abort(). */
#define ABORT_EXIT_CODE 3

void abort(void)
{
    static const char msg[] = "abnormal program termination\r\n";
    ULONG written;
    DosWrite(HF_STDERR, msg, sizeof msg - 1, &written);
    DosExit(EXIT_PROCESS, ABORT_EXIT_CODE);
}

#if defined(__x86_64__)
/* A function found the stack protector's value below its return address
 * changed: a buffer on the stack was written past its end. Nothing of the
 * program can be trusted any more, so its exit functions do not run. */
void __stack_chk_fail(void)
{
    static const char msg[] = "a buffer on the stack was written past its end\r\n";
    ULONG written;
    DosWrite(HF_STDERR, msg, sizeof msg - 1, &written);
    abort();
}
#endif

void __assert_fail(const char *expr, const char *file, int line)
{
    fprintf(stderr, "Assertion failed: %s, file %s, line %d\n", expr, file, line);
    abort();
}

/* ── The environment ────────────────────────────────────────────────── */
/* A DLL's copy of the runtime has no crt0 to set __libc_env (and a DLL may
 * define its own _DLL_InitTerm): there the process's environment comes from
 * its PIB (code review 2026-12-04: getenv always returned NULL in DLLs). */
static char *environment(void)
{
    if (!__libc_env) {
        PTIB tib;
        PPIB pib;
        if (DosGetInfoBlocks(&tib, &pib) == NO_ERROR && pib) __libc_env = pib->pib_pchenv;
    }
    return __libc_env;
}

char *getenv(const char *name)
{
    size_t n = strlen(name);
    for (char *p = environment(); p && *p; p += strlen(p) + 1)
        if (!strnicmp(p, name, n) && p[n] == '=') return p + n + 1;
    return NULL;
}

/* ── Numbers ────────────────────────────────────────────────────────── */
int abs(int n)               { return n < 0 ? -n : n; }
long labs(long n)            { return n < 0 ? -n : n; }
long long llabs(long long n) { return n < 0 ? -n : n; }

div_t div(int num, int den)
{
    div_t r = { num / den, num % den };
    return r;
}

ldiv_t ldiv(long num, long den)
{
    ldiv_t r = { num / den, num % den };
    return r;
}

lldiv_t lldiv(long long num, long long den)
{
    lldiv_t r = { num / den, num % den };
    return r;
}

static int digit_value(int c)
{
    if (isdigit(c)) return c - '0';
    if (isalpha(c)) return tolower(c) - 'a' + 10;
    return 99;
}

/* The common part of the strto* functions: the magnitude, clamped to
 * `limit` (`*overflow` set then), the sign, and where the number ended. */
static unsigned long long parse_number(const char *s, char **end, int base,
                                       unsigned long long limit, int *negative, int *overflow_out)
{
    const char *p = s;
    *negative = *overflow_out = 0;
    if (base < 0 || base == 1 || base > 36) {
        if (end) *end = (char *)s;
        errno = EINVAL;
        return 0;
    }
    while (isspace((unsigned char)*p)) p++;
    if (*p == '+' || *p == '-') *negative = (*p++ == '-');
    if ((base == 0 || base == 16) && p[0] == '0' && (p[1] == 'x' || p[1] == 'X')
        && digit_value((unsigned char)p[2]) < 16) {
        p += 2;
        base = 16;
    } else if (base == 0) {
        base = (*p == '0') ? 8 : 10;
    }
    unsigned long long value = 0;
    int any = 0, overflow = 0;
    for (;; p++) {
        int d = digit_value((unsigned char)*p);
        if (d >= base) break;
        any = 1;
        if (value > (limit - (unsigned)d) / (unsigned)base) overflow = 1;
        else value = value * (unsigned)base + (unsigned)d;
    }
    if (end) *end = (char *)(any ? p : s);
    *overflow_out = overflow;
    if (overflow) { errno = ERANGE; return limit; }
    return value;
}

long strtol(const char *s, char **end, int base)
{
    int neg, over;
    unsigned long long v = parse_number(s, end, base, (unsigned long long)LONG_MAX + 1, &neg, &over);
    if (!neg && v > LONG_MAX) { errno = ERANGE; return LONG_MAX; }
    return neg ? (long)(0 - v) : (long)v;
}

unsigned long strtoul(const char *s, char **end, int base)
{
    int neg, over;
    unsigned long long v = parse_number(s, end, base, ULONG_MAX, &neg, &over);
    /* Out of range is ULONG_MAX whatever the sign (C99 7.20.1.4; code
     * review 2026-12-03: "-99999999999" gave 1). */
    if (over) return ULONG_MAX;
    return neg ? (unsigned long)(0 - v) : (unsigned long)v;
}

long long strtoll(const char *s, char **end, int base)
{
    int neg, over;
    unsigned long long v = parse_number(s, end, base, (unsigned long long)LLONG_MAX + 1, &neg, &over);
    if (!neg && v > LLONG_MAX) { errno = ERANGE; return LLONG_MAX; }
    return neg ? (long long)(0 - v) : (long long)v;
}

unsigned long long strtoull(const char *s, char **end, int base)
{
    int neg, over;
    unsigned long long v = parse_number(s, end, base, ULLONG_MAX, &neg, &over);
    if (over) return ULLONG_MAX;
    return neg ? 0 - v : v;
}

int atoi(const char *s)  { return (int)strtol(s, NULL, 10); }
long atol(const char *s) { return strtol(s, NULL, 10); }

/* ── Sorting and searching ──────────────────────────────────────────── */
static void swap_bytes(unsigned char *a, unsigned char *b, size_t n)
{
    while (n--) { unsigned char t = *a; *a++ = *b; *b++ = t; }
}

/* Shell sort: no recursion and no extra memory. */
void qsort(void *base, size_t count, size_t size, int (*cmp)(const void *, const void *))
{
    unsigned char *b = base;
    size_t gap = 1;
    while (gap < count / 3) gap = gap * 3 + 1;
    for (; gap > 0; gap /= 3)
        for (size_t i = gap; i < count; i++)
            for (size_t j = i; j >= gap && cmp(b + (j - gap) * size, b + j * size) > 0; j -= gap)
                swap_bytes(b + (j - gap) * size, b + j * size, size);
}

void *bsearch(const void *key, const void *base, size_t count, size_t size,
              int (*cmp)(const void *, const void *))
{
    const unsigned char *b = base;
    while (count > 0) {
        const unsigned char *mid = b + (count / 2) * size;
        int c = cmp(key, mid);
        if (c == 0) return (void *)mid;
        if (c > 0) { b = mid + size; count -= count / 2 + 1; }
        else count /= 2;
    }
    return NULL;
}

/* ── rand (the C standard's example generator) ──────────────────────── */
static unsigned long rand_next = 1;

int rand(void)
{
    rand_next = rand_next * 1103515245UL + 12345UL;
    return (int)((rand_next / 65536UL) % (RAND_MAX + 1UL));
}

void srand(unsigned seed)
{
    rand_next = seed;
}

/* ── Round nine T3: what libc++'s <cstdlib> names ───────────────────── */

long long atoll(const char *s) { return strtoll(s, NULL, 10); }

/* The C locale: every character one byte (MB_CUR_MAX 1), no state. */
int mblen(const char *s, size_t n)
{
    if (!s) return 0;
    if (n == 0) return -1;
    return *s ? 1 : 0;
}

/* at_quick_exit's functions, run newest first by quick_exit (C11
 * 7.22.4.3), which then ends the process as _Exit does: no atexit
 * functions, no streams closed. */
#define QUICK_EXIT_MAX 32
static void (*quick_fns[QUICK_EXIT_MAX])(void);
static int quick_count;

int at_quick_exit(void (*fn)(void))
{
    __libc_lock(&exit_lock);
    int ok = quick_count < QUICK_EXIT_MAX;
    if (ok) quick_fns[quick_count++] = fn;
    __libc_unlock(&exit_lock);
    return ok ? 0 : -1;
}

void quick_exit(int status)
{
    for (;;) {
        __libc_lock(&exit_lock);
        void (*fn)(void) = quick_count ? quick_fns[--quick_count] : NULL;
        __libc_unlock(&exit_lock);
        if (!fn) break;
        fn();
    }
    _Exit(status);
}

/* C99 7.20.4.6 over DosExecPgm: COMSPEC (else CMD.EXE) with /C and the
 * command, waited for; its exit code, or -1 with errno. */
int system(const char *cmd)
{
    if (!cmd) return 1;
    const char *shell = getenv("COMSPEC");
    if (!shell || !*shell) shell = "CMD.EXE";
    size_t sl = strlen(shell), cl = strlen(cmd);
    /* "shell\0/C cmd\0\0": the program's name, then its arguments. */
    char *args = malloc(sl + 1 + 3 + cl + 2);
    if (!args) { errno = ENOMEM; return -1; }
    memcpy(args, shell, sl + 1);
    memcpy(args + sl + 1, "/C ", 3);
    memcpy(args + sl + 4, cmd, cl + 1);
    args[sl + 4 + cl + 1] = '\0';
    RESULTCODES result;
    char failed[CCHMAXPATH];
    APIRET rc = DosExecPgm(failed, sizeof failed, EXEC_SYNC, args, NULL, &result, shell);
    free(args);
    if (rc != NO_ERROR) { errno = __libc_errno_of(rc); return -1; }
    return (int)result.codeResult;
}
