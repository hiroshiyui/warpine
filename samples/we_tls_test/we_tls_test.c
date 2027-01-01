/* SPDX-License-Identifier: GPL-3.0-or-later */
/* samples/we_tls_test - thread-local variables of WE programs (ADR-0248),
 * built by GCC or clang. It prints an ok or FAIL line for each check:
 *   - first values, zeros and alignment in the first thread and in THREADS
 *     more, of this file's variables and another's, each thread's its own;
 *   - errno is each thread's own;
 *   - %fs:0 holds its own address, %fs:8 the thread's TIB;
 *   - a DLL loaded while the threads wait has its variables in each of
 *     them, in its initialization and in a thread started later; freed and
 *     loaded again, they have their first values again;
 *   - one with more variables than there is room for is refused, and the
 *     other DLL still loads;
 *   - longjmp takes an exception handler off the chain;
 *   - a child process that writes past a buffer's end is ended.
 * `old`: WE_TLSD.DLL is one made before thread-local storage, and refused.
 * `smash`: the child. */
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <errno.h>
#include <setjmp.h>
#include <stdio.h>
#include <string.h>

#include "we_tls.h"

#define THREADS 12
#define STACK   0x10000
#define FIRST   0x5A5A
/* What the SDK has no name for (ERROR_BAD_DYNALINK in bseerr.h). */
#define BAD_DYNALINK 213

typedef ULONG (APIENTRY *COUNT)(void);
typedef char *(APIENTRY *TEXT)(void);

static _Thread_local int mine = FIRST;
static _Thread_local char zeros[200];
static _Alignas(256) _Thread_local int aligned = 7;

static int passed, failed;

static void check(int ok, const char *what)
{
    printf("%s %s\n", ok ? "ok  " : "FAIL", what);
    if (ok) passed++; else failed++;
}

static int all_zero(const void *at, size_t n)
{
    const char *p = at;
    while (n && !*p) { p++; n--; }
    return n == 0;
}

static int as_first(void)
{
    return mine == FIRST && aligned == 7 && (ULONG_PTR)&aligned % 256 == 0 && all_zero(zeros, sizeof zeros)
        && other_value == OTHER_FIRST && all_zero(other_zeros, sizeof other_zeros) && errno == 0;
}

static ULONG_PTR fs_word(ULONG_PTR at)
{
    ULONG_PTR value;
    __asm__ volatile("movq %%fs:(%1), %0" : "=r"(value) : "r"(at));
    return value;
}

static int fs_is_right(void)
{
    PTIB tib;
    PPIB pib;
    DosGetInfoBlocks(&tib, &pib);
    return *(ULONG_PTR *)fs_word(0) == fs_word(0) && fs_word(0) % 4096 == 0 && fs_word(8) == (ULONG_PTR)tib;
}

static struct {
    int   first, kept, fs, dll_first, dll_kept;
    void *at;
} seen[THREADS];
static HEV started, loaded;
static COUNT count;
static TEXT text;

static int dll_as_first(void) { return text() && !strcmp(text(), "first") && count() == 1001; }

static void APIENTRY worker(ULONG_PTR arg)
{
    int i = (int)arg;
    ULONG posts;
    seen[i].first = as_first();
    seen[i].fs = fs_is_right();
    seen[i].at = &mine;
    mine = errno = i;
    other_value = i;
    memset(zeros, i, sizeof zeros);
    memset(other_zeros, i, sizeof other_zeros);
    DosPostEventSem(started);
    DosWaitEventSem(loaded, SEM_INDEFINITE_WAIT);
    DosQueryEventSem(loaded, &posts);
    /* The DLL came while this thread waited. */
    seen[i].dll_first = dll_as_first();
    for (int n = 0; n < i; n++) count();
    sprintf(text(), "thread %d", i);
    DosSleep(20);
    char mine_too[32];
    sprintf(mine_too, "thread %d", i);
    seen[i].dll_kept = count() == 1002 + (ULONG)i && !strcmp(text(), mine_too);
    seen[i].kept = mine == i && errno == i && other_value == (unsigned long)i
        && zeros[0] == i && zeros[sizeof zeros - 1] == i && other_zeros[99] == i;
}

static int late_ok;
static void APIENTRY late(ULONG_PTR arg)
{
    (void)arg;
    late_ok = as_first() && dll_as_first();
}

static APIRET load(const char *name, HMODULE *module)
{
    char object[64] = "";
    APIRET rc = DosLoadModule((PSZ)object, sizeof object, (PCSZ)name, module);
    if (rc == NO_ERROR && strcmp(name, "WE_TLSB")) {
        DosQueryProcAddr(*module, 0, (PCSZ)"WeTlsCount", (PFN *)&count);
        DosQueryProcAddr(*module, 0, (PCSZ)"WeTlsText", (PFN *)&text);
    }
    return rc;
}

static ULONG APIENTRY handler(PEXCEPTIONREPORTRECORD r, PEXCEPTIONREGISTRATIONRECORD g, PCONTEXTRECORD c, PVOID d)
{
    (void)r; (void)g; (void)c; (void)d;
    return XCPT_CONTINUE_SEARCH;
}

static int every(size_t member)
{
    for (int i = 0; i < THREADS; i++)
        if (!*(int *)((char *)&seen[i] + member)) return 0;
    return 1;
}
#define EVERY(member) every(__builtin_offsetof(__typeof__(seen[0]), member))

int main(int argc, char **argv)
{
    if (argc > 1 && !strcmp(argv[1], "smash")) return smash(argv[0], 64);
    HMODULE module = 0;
    if (argc > 1 && !strcmp(argv[1], "old")) {
        check(load("WE_TLSD", &module) == BAD_DYNALINK, "a DLL made before thread-local storage is refused");
        printf("we_tls_test: %s\n", failed ? "failed" : "done");
        return failed != 0;
    }

    check(as_first(), "the first thread's variables have their first values");
    check(fs_is_right(), "FS holds its own address and the TIB's");

    DosCreateEventSem(NULL, &started, 0, FALSE);
    DosCreateEventSem(NULL, &loaded, 0, FALSE);
    TID tids[THREADS];
    for (ULONG_PTR i = 0; i < THREADS; i++) DosCreateThread(&tids[i], worker, i, CREATE_READY, STACK);
    for (ULONG posts = 0; posts < THREADS; DosSleep(5)) DosQueryEventSem(started, &posts);
    check(as_first(), "what threads do with theirs does not change it");

    HMODULE big;
    check(load("WE_TLSB", &big) == ERROR_NOT_ENOUGH_MEMORY, "a DLL with more than there is room for is refused");
    check(load("WE_TLSD", &module) == NO_ERROR, "a DLL with thread-local variables loads");
    if (!module) return 1;
    COUNT at_init;
    DosQueryProcAddr(module, 0, (PCSZ)"WeTlsInit", (PFN *)&at_init);
    check(at_init() == 1000, "they have their first values when it is initialized");
    DosPostEventSem(loaded);
    for (int i = 0; i < THREADS; i++) DosWaitThread(&tids[i], DCWW_WAIT);
    int apart = 1;
    for (int i = 0; i < THREADS; i++)
        for (int j = 0; j < i; j++)
            if (seen[i].at == seen[j].at || seen[i].at == &mine) apart = 0;
    check(EVERY(first), "each new thread's variables have their first values");
    check(EVERY(fs), "and its FS its own address and its TIB's");
    check(apart && EVERY(kept), "and are its own, errno too");
    check(EVERY(dll_first), "each thread there was has the DLL's variables");
    check(EVERY(dll_kept), "and has them for itself");
    check(dll_as_first(), "and so has the first thread");

    TID tid;
    DosCreateThread(&tid, late, 0, CREATE_READY, STACK);
    DosWaitThread(&tid, DCWW_WAIT);
    check(late_ok, "a thread started later has them too");

    strcpy(text(), "changed");
    check(DosFreeModule(module) == NO_ERROR && load("WE_TLSD", &module) == NO_ERROR, "the DLL is freed and loaded again");
    check(dll_as_first() && mine == FIRST, "and its variables have their first values again");

    static jmp_buf back;
    EXCEPTIONREGISTRATIONRECORD record = { 0, handler };
    ULONG_PTR chain = *(ULONG_PTR *)fs_word(8);
    if (setjmp(back) == 0) {
        DosSetExceptionHandler(&record);
        if (*(ULONG_PTR *)fs_word(8) != chain) longjmp(back, 1);
        check(0, "a handler is registered");
    } else {
        check(*(ULONG_PTR *)fs_word(8) == chain, "longjmp takes a handler off the chain");
    }

    check(smash("unharmed", 8) == 'u', "a function with the stack protector returns");
    PTIB tib;
    PPIB pib;
    DosGetInfoBlocks(&tib, &pib);
    char self[CCHMAXPATH], object[64];
    RESULTCODES result = { 99, 99 };
    DosQueryModuleName(pib->pib_hmte, sizeof self, (PSZ)self);
    DosExecPgm((PSZ)object, sizeof object, EXEC_SYNC, (PCSZ)"we_tls_test\0smash\0", NULL, &result, (PCSZ)self);
    check(result.codeTerminate == TC_EXIT && result.codeResult != 0 && result.codeResult != 99,
          "and ends the program when a buffer is written past its end");

    printf("we_tls_test: %d passed, %d failed: %s\n", passed, failed, failed ? "failed" : "done");
    return failed != 0;
}
