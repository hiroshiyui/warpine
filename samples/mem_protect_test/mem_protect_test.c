/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * mem_protect_test.c - page states of allocated memory (ADR-0114)
 *
 * DosAllocMem reserves pages, committed with PAG_COMMIT; DosSetMem commits,
 * decommits and changes their access; DosQueryMem reports them (Control
 * Program Programming Reference). Checks:
 *   - a reserved page, a read-only page written, and a decommitted page
 *     raise XCPT_ACCESS_VIOLATION; committed pages start zeroed;
 *   - DosQueryMem's flags and sizes, PAG_BASE on the first page;
 *   - a guard page raises XCPT_GUARD_PAGE_VIOLATION once, with the access
 *     and address, and the program goes on; with no handler it goes on too;
 *     PAG_GUARD on DosAllocMem makes every page a guard page;
 *   - DosSetMem's and DosAllocMem's errors;
 *   - a page made read-only by one thread faults on another thread that
 *     wrote it just before (its TLB must forget the old entry);
 *   - the program's code object (no write flag) can be read, not written;
 *   - memory freed with DosFreeMem cannot be touched any more, nor memory
 *     never allocated; DosQueryMem reports freed memory as PAG_FREE and
 *     the program's code as committed, read-only and executable, its
 *     data as not executable.
 * A probe that faults is left by longjmp from the exception handler.
 *
 * Output: "mem_protect_test: <name>: ok" / "...: FAIL", then
 * "mem_protect_test: done <passed>/<total>". Only DosWrite.
 */
#define INCL_DOS
#define INCL_DOSEXCEPTIONS
#define INCL_DOSERRORS
#include <os2.h>
#include <string.h>
#include <setjmp.h>

#define PAGE     4096UL
#define RW       (PAG_READ | PAG_WRITE)
#define THREAD_STACK 0x8000UL
/* Near the top of Warpine's allocator region, which no program here reaches. */
#define NEVER_ALLOCATED 0x0DF00000UL

static int passed = 0, total = 0;

/* DosQueryMemState and DosDumpProcess (the Toolkit's addendum), found in
 * DOSCALLS by ordinal: Open Watcom's import library has neither. */
typedef APIRET (APIENTRY *PFN_MEMSTATE)(PVOID, PULONG, PULONG);
typedef APIRET (APIENTRY *PFN_DUMP)(ULONG, ULONG, PID);
#define ORD_DOSDUMPPROCESS   113
#define ORD_DOSQUERYMEMSTATE 307

static void say(const char *s)
{
    ULONG n;
    DosWrite(1, (PVOID)s, strlen(s), &n);
}

static void check(const char *what, int good)
{
    total++;
    if (good) passed++;
    say("mem_protect_test: "); say(what); say(good ? ": ok\r\n" : ": FAIL\r\n");
}

/* ---------- probes: an access violation left by longjmp ---------- */

static jmp_buf       probe_env;
static volatile ULONG probe_code, probe_sink;

static ULONG APIENTRY probe_handler(PEXCEPTIONREPORTRECORD rep, PEXCEPTIONREGISTRATIONRECORD reg,
                                    PCONTEXTRECORD ctx, PVOID unused)
{
    (void)reg; (void)ctx; (void)unused;
    if (rep->fHandlerFlags & (EH_UNWINDING | EH_EXIT_UNWIND)) {
        return XCPT_CONTINUE_SEARCH;
    }
    if (rep->ExceptionNum == XCPT_ACCESS_VIOLATION) {
        probe_code = rep->ExceptionNum;
        longjmp(probe_env, 1);
    }
    return XCPT_CONTINUE_SEARCH;
}

static void read_at(PVOID p)  { probe_sink = *(volatile ULONG *)p; }
static void write_at(PVOID p) { *(volatile ULONG *)p = 0x12345678UL; }

/* Whether the probe at p raises an access violation. */
static int faults(void (*probe)(PVOID), PVOID p)
{
    EXCEPTIONREGISTRATIONRECORD rec;

    memset(&rec, 0, sizeof(rec));
    rec.ExceptionHandler = probe_handler;
    probe_code = 0;
    DosSetExceptionHandler(&rec);
    if (setjmp(probe_env) == 0) {
        probe(p);
    }
    DosUnsetExceptionHandler(&rec);
    return probe_code == XCPT_ACCESS_VIOLATION;
}

static int query_is(PVOID p, ULONG ask, ULONG want_cb, ULONG want_flags)
{
    ULONG cb = ask, fl = 0;
    return DosQueryMem(p, &cb, &fl) == NO_ERROR && cb == want_cb && fl == want_flags;
}

/* ---------- guard pages ---------- */

static volatile ULONG guard_hits, guard_access, guard_addr;

static ULONG APIENTRY guard_handler(PEXCEPTIONREPORTRECORD rep, PEXCEPTIONREGISTRATIONRECORD reg,
                                    PCONTEXTRECORD ctx, PVOID unused)
{
    (void)reg; (void)ctx; (void)unused;
    if (rep->ExceptionNum == XCPT_GUARD_PAGE_VIOLATION) {
        guard_hits++;
        guard_access = rep->ExceptionInfo[0];
        guard_addr = rep->ExceptionInfo[1];
        return XCPT_CONTINUE_EXECUTION;
    }
    return XCPT_CONTINUE_SEARCH;
}

/* ---------- another thread's TLB ---------- */

static HEV          wrote, protected_now;
static PULONG       shared_page;
static volatile int second_faulted = -1;

static void APIENTRY second(ULONG arg)
{
    ULONG posts;
    (void)arg;
    shared_page[0] = 1;                    /* its TLB holds a writable entry */
    DosPostEventSem(wrote);
    DosWaitEventSem(protected_now, SEM_INDEFINITE_WAIT);
    DosResetEventSem(protected_now, &posts);
    second_faulted = faults(write_at, shared_page);
}

/* A thread writing all the time, in guest code when the page turns
 * read-only: once DosSetMem returns, none of its writes lands (a TLB
 * shootdown, ADR-0114 addendum). */
static PULONG       spun_page;
static volatile int spinner_faulted = -1;

static void spin_write(PVOID p)
{
    volatile ULONG *w = (volatile ULONG *)p;
    for (;;) *w = *w + 1;
}

static void APIENTRY spinner(ULONG arg)
{
    (void)arg;
    spinner_faulted = faults(spin_write, spun_page);
}

int main(void)
{
    PBYTE  p;
    volatile BYTE *g;                      /* guard-page stores stay apart */
    PVOID  q;
    TID    tid;
    EXCEPTIONREGISTRATIONRECORD rec;
    ULONG  i, zero;

    /* Reserved, then committed. */
    check("DosAllocMem reserves 3 pages", DosAllocMem((PPVOID)&p, 3 * PAGE, RW) == NO_ERROR);
    check("DosQueryMem: reserved, the base", query_is(p, 3 * PAGE, 3 * PAGE, RW | PAG_BASE));
    check("a reserved page cannot be read", faults(read_at, p));
    check("nor written", faults(write_at, p + PAGE));
    check("DosSetMem commits a page", DosSetMem(p + PAGE, PAGE, PAG_COMMIT | PAG_DEFAULT) == NO_ERROR);
    check("DosQueryMem: committed, not the base", query_is(p + PAGE, 3 * PAGE, PAGE, RW | PAG_COMMIT));
    {
        HMODULE      dos;
        PFN_MEMSTATE memstate = NULL;
        PFN_DUMP     dump = NULL;
        ULONG        size, state;
        if (DosQueryModuleHandle("DOSCALLS", &dos) == NO_ERROR) {
            DosQueryProcAddr(dos, ORD_DOSQUERYMEMSTATE, NULL, (PFN *)&memstate);
            DosQueryProcAddr(dos, ORD_DOSDUMPPROCESS, NULL, (PFN *)&dump);
        }
        size = 3 * PAGE;
        check("DosQueryMemState: the committed page present, its run alone",
              memstate && memstate(p + PAGE, &size, &state) == NO_ERROR && size == PAGE && (state & 3) == 1);
        size = PAGE;
        check("DosQueryMemState: a reserved page not present",
              memstate && memstate(p, &size, &state) == NO_ERROR && (state & 3) == 0);
        check("DosDumpProcess: no dump while process dumps are off",
              dump && dump(DDP_PERFORMPROCDUMP, 0, 0) == ERROR_INVALID_PARAMETER);
        check("DosDumpProcess: a dump once they are on",
              dump && dump(1, 0, 0) == NO_ERROR && dump(DDP_PERFORMPROCDUMP, 0, 0) == NO_ERROR
              && dump(0, 0, 0) == NO_ERROR);
    }
    zero = 1;
    for (i = 0; i < PAGE; i++) zero &= p[PAGE + i] == 0;
    check("a committed page starts zeroed", zero);
    check("a committed page can be written", !faults(write_at, p + PAGE));
    check("its neighbours stay reserved", faults(read_at, p) && faults(read_at, p + 2 * PAGE));

    /* Read-only, after a write: this thread's TLB must forget the entry. */
    check("DosSetMem makes it read-only", DosSetMem(p + PAGE, PAGE, PAG_READ) == NO_ERROR);
    check("DosQueryMem: read-only", query_is(p + PAGE, PAGE, PAGE, PAG_READ | PAG_COMMIT));
    check("a read-only page cannot be written", faults(write_at, p + PAGE));
    check("but can be read", !faults(read_at, p + PAGE) && probe_sink == 0x12345678UL);
    check("DosSetMem makes it writable again", DosSetMem(p + PAGE, PAGE, RW) == NO_ERROR && !faults(write_at, p + PAGE));

    /* Decommitted. */
    check("DosSetMem decommits it", DosSetMem(p + PAGE, PAGE, PAG_DECOMMIT) == NO_ERROR);
    check("a decommitted page cannot be read", faults(read_at, p + PAGE));
    check("recommitted, it is zero again", DosSetMem(p + PAGE, PAGE, PAG_COMMIT | RW) == NO_ERROR
          && *(PULONG)(p + PAGE) == 0);

    /* Errors. */
    check("committing a committed page: ERROR_ACCESS_DENIED", DosSetMem(p + PAGE, PAGE, PAG_COMMIT | RW) == ERROR_ACCESS_DENIED);
    check("decommitting a reserved page: ERROR_ACCESS_DENIED", DosSetMem(p, PAGE, PAG_DECOMMIT) == ERROR_ACCESS_DENIED);
    check("past the allocation: ERROR_INVALID_ADDRESS", DosSetMem(p + 2 * PAGE, 2 * PAGE, PAG_COMMIT | RW) == ERROR_INVALID_ADDRESS);
    check("COMMIT and DECOMMIT together: ERROR_INVALID_PARAMETER", DosSetMem(p, PAGE, PAG_COMMIT | PAG_DECOMMIT) == ERROR_INVALID_PARAMETER);
    check("DosAllocMem without access: ERROR_INVALID_PARAMETER", DosAllocMem(&q, PAGE, PAG_COMMIT) == ERROR_INVALID_PARAMETER);
    check("DosAllocMem of 0 bytes: ERROR_INVALID_PARAMETER", DosAllocMem(&q, 0, PAG_COMMIT | RW) == ERROR_INVALID_PARAMETER);
    /* Warpine's WRP_OBJ_AREA (0x40000000), a WE program's alone. */
    check("DosAllocMem with a WE program's area flag: ERROR_INVALID_PARAMETER", DosAllocMem(&q, PAGE, RW | 0x40000000) == ERROR_INVALID_PARAMETER);
    check("DosFreeMem", DosFreeMem(p) == NO_ERROR);

    /* Guard pages. */
    check("DosAllocMem with a guard page", DosAllocMem((PPVOID)&p, 2 * PAGE, PAG_COMMIT | RW | PAG_GUARD) == NO_ERROR);
    check("DosQueryMem: the guard", query_is(p, PAGE, PAGE, RW | PAG_COMMIT | PAG_GUARD | PAG_BASE));
    memset(&rec, 0, sizeof(rec));
    rec.ExceptionHandler = guard_handler;
    DosSetExceptionHandler(&rec);
    g = p;
    g[8] = 0x5A;
    check("touching it raises XCPT_GUARD_PAGE_VIOLATION once", guard_hits == 1);
    check("with the access and the address", guard_access == XCPT_WRITE_ACCESS && guard_addr == (ULONG)(p + 8));
    check("the write went through", g[8] == 0x5A);
    g[9] = 0x5B;
    check("the guard is gone from that page only", guard_hits == 1
          && query_is(p, 2 * PAGE, PAGE, RW | PAG_COMMIT | PAG_BASE)
          && query_is(p + PAGE, PAGE, PAGE, RW | PAG_COMMIT | PAG_GUARD));
    DosUnsetExceptionHandler(&rec);
    g[PAGE] = 0x77;
    check("with no handler, the program goes on", g[PAGE] == 0x77 && query_is(p + PAGE, PAGE, PAGE, RW | PAG_COMMIT));
    check("DosSetMem sets a guard again", DosSetMem(p, PAGE, RW | PAG_GUARD) == NO_ERROR
          && query_is(p, PAGE, PAGE, RW | PAG_COMMIT | PAG_GUARD | PAG_BASE));
    DosFreeMem(p);

    /* Freed and never allocated memory. */
    check("DosAllocMem, written", DosAllocMem((PPVOID)&p, PAGE, PAG_COMMIT | RW) == NO_ERROR && !faults(write_at, p));
    {
        /* Queried at once: handling an exception allocates memory, which
         * may be this block again. */
        ULONG cb = PAGE, fl = 0;
        check("DosFreeMem, then DosQueryMem: PAG_FREE",
              DosFreeMem(p) == NO_ERROR && DosQueryMem(p, &cb, &fl) == NO_ERROR && fl == PAG_FREE);
        check("freed, it cannot be read", faults(read_at, p));
        check("memory never allocated cannot be read", faults(read_at, (PVOID)NEVER_ALLOCATED));
        cb = PAGE;
        check("DosQueryMem: the program's code is committed, read-only",
              DosQueryMem((PVOID)check, &cb, &fl) == NO_ERROR
              && (fl & (PAG_COMMIT | PAG_READ | PAG_WRITE | PAG_FREE)) == (PAG_COMMIT | PAG_READ));
        check("and executable", (fl & PAG_EXECUTE) != 0);
        cb = PAGE;
        check("DosQueryMem: the program's data is not executable",
              DosQueryMem((PVOID)&passed, &cb, &fl) == NO_ERROR
              && (fl & (PAG_COMMIT | PAG_WRITE | PAG_EXECUTE)) == (PAG_COMMIT | PAG_WRITE));
    }

    /* The program's own code. */
    check("the program's code can be read", !faults(read_at, (PVOID)check));
    check("but not written", faults(write_at, (PVOID)check));

    /* Another thread's TLB. */
    DosCreateEventSem(NULL, &wrote, 0, FALSE);
    DosCreateEventSem(NULL, &protected_now, 0, FALSE);
    DosAllocMem((PPVOID)&shared_page, PAGE, PAG_COMMIT | RW);
    if (DosCreateThread(&tid, (PFNTHREAD)second, 0, 0, THREAD_STACK) == NO_ERROR) {
        ULONG posts;
        DosWaitEventSem(wrote, SEM_INDEFINITE_WAIT);
        DosResetEventSem(wrote, &posts);
        DosSetMem(shared_page, PAGE, PAG_READ);
        DosPostEventSem(protected_now);
        DosWaitThread(&tid, DCWW_WAIT);
        check("read-only on another thread that wrote it", second_faulted == 1);
    } else {
        check("DosCreateThread", 0);
    }

    /* Another thread writing when the page turns read-only. */
    DosAllocMem((PPVOID)&spun_page, PAGE, PAG_COMMIT | RW);
    if (DosCreateThread(&tid, (PFNTHREAD)spinner, 0, 0, THREAD_STACK) == NO_ERROR) {
        ULONG before, after;
        while (*(volatile ULONG *)spun_page < 100000UL) DosSleep(0);
        DosSetMem(spun_page, PAGE, PAG_READ);
        before = *(volatile ULONG *)spun_page;
        DosSleep(50);
        after = *(volatile ULONG *)spun_page;
        DosWaitThread(&tid, DCWW_WAIT);
        check("no write of a running thread lands after DosSetMem returns", before == after);
        check("the running thread faults", spinner_faulted == 1);
    } else {
        check("DosCreateThread", 0);
    }

    say("mem_protect_test: done ");
    {
        char buf[24];
        int  n = 0, t = total, k;
        char tmp[12];
        for (k = 0; k < 2; k++) {
            int v = k ? t : passed, j = 0;
            do { tmp[j++] = (char)('0' + v % 10); v /= 10; } while (v);
            while (j) buf[n++] = tmp[--j];
            if (!k) buf[n++] = '/';
        }
        buf[n++] = '\r'; buf[n++] = '\n'; buf[n] = '\0';
        say(buf);
    }
    return passed == total ? 0 : 1;
}
