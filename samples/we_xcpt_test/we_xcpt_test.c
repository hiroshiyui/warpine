/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_xcpt_test - a WE program's exception handlers (ADR-0180 addendum,
 * Warpine's own 64-bit layouts): a handler fixes a write to a NULL page
 * and continues, the x87 / SSE state kept across it; a breakpoint passes
 * an inner handler that searches on to an outer one; DosRaiseException
 * with parameters; DosUnwindException unwinds an inner handler; longjmp
 * out of a handler unwinds the handlers registered since setjmp; signals
 * reach a handler, each continued one acknowledged, and a read one
 * interrupts is made again; a guard page reaches
 * a handler searching on and then gives way, a CLI is reported as a
 * privileged instruction and skipped, an access violation is flagged
 * non-continuable (ADR-0180 addendum part 13); then, with no handler left,
 * a fault ends the program as a trap. Each check prints an ok / FAIL
 * line through DosWrite (unbuffered), then "done N/M".
 *
 * `we_xcpt_test raise`: a DosRaiseException nobody handles ends the
 * program after its exit list, whose routine is given TC_EXCEPTION. */
#define INCL_DOS
#include <os2.h>
#include <setjmp.h>
#include <string.h>

static int passed, total;

static void say(const char *s)
{
    ULONG n;
    DosWrite(1, (PVOID)s, strlen(s), &n);
}

static void check(const char *what, int ok)
{
    total++;
    if (ok) passed++;
    say("we_xcpt_test: ");
    say(what);
    say(ok ? ": ok\n" : ": FAIL\n");
}

/* `movl $1, (%rax)`: 6 bytes, skipped by the fixer. */
#define FAULTING_STORE_LEN 6

static volatile double clobber = 1.0;
static int fixer_calls, inner_calls, outer_calls, unwound;
static ULONG raised_info0, raised_info1;

static ULONG guard_seen, guard_other, privileged_seen;
static volatile char *guard_target;

/* Sees a guard page and searches on (the page then gives way, as with no
 * handler); a privileged instruction is skipped (CLI: 1 byte). */
static ULONG APIENTRY watcher(PEXCEPTIONREPORTRECORD r, PEXCEPTIONREGISTRATIONRECORD reg, PCONTEXTRECORD c, PVOID d)
{
    (void)reg; (void)d;
    if (r->ExceptionNum == XCPT_GUARD_PAGE_VIOLATION && r->cParameters == 2 && r->fHandlerFlags == 0) {
        /* The stack's own guard pages come here too as it grows. */
        if (r->ExceptionInfo[1] == (ULONG_PTR)guard_target) guard_seen++; else guard_other++;
        return XCPT_CONTINUE_SEARCH;
    }
    if (r->ExceptionNum == XCPT_PRIVILEGED_INSTRUCTION) {
        privileged_seen++;
        c->ctx_RegRip += 1;
        return XCPT_CONTINUE_EXECUTION;
    }
    return XCPT_CONTINUE_SEARCH;
}

static ULONG fixer_flags;

static ULONG APIENTRY fixer(PEXCEPTIONREPORTRECORD r, PEXCEPTIONREGISTRATIONRECORD reg, PCONTEXTRECORD c, PVOID d)
{
    (void)reg; (void)d;
    fixer_calls++;
    /* Floating-point work of its own, in the registers the faulting code uses. */
    clobber = clobber * 3.0 + 0.5;
    __asm__ volatile("xorps %%xmm7, %%xmm7" ::: "xmm7");
    if (r->ExceptionNum == XCPT_ACCESS_VIOLATION && r->ExceptionInfo[0] == XCPT_WRITE_ACCESS && r->ExceptionInfo[1] == 16) {
        fixer_flags = r->fHandlerFlags;
        c->ctx_RegRip += FAULTING_STORE_LEN;
        c->ctx_RegRax = 42;
        return XCPT_CONTINUE_EXECUTION;
    }
    if (r->ExceptionNum == 0xE0000001UL && r->cParameters == 2) {
        raised_info0 = (ULONG)r->ExceptionInfo[0];
        raised_info1 = (ULONG)r->ExceptionInfo[1];
        return XCPT_CONTINUE_EXECUTION;
    }
    return XCPT_CONTINUE_SEARCH;
}

static ULONG APIENTRY inner(PEXCEPTIONREPORTRECORD r, PEXCEPTIONREGISTRATIONRECORD reg, PCONTEXTRECORD c, PVOID d)
{
    (void)reg; (void)c; (void)d;
    if (r->fHandlerFlags & EH_UNWINDING) { unwound++; return XCPT_CONTINUE_SEARCH; }
    inner_calls++;
    return XCPT_CONTINUE_SEARCH;
}

static PEXCEPTIONREGISTRATIONRECORD outer_reg;

static ULONG APIENTRY outer(PEXCEPTIONREPORTRECORD r, PEXCEPTIONREGISTRATIONRECORD reg, PCONTEXTRECORD c, PVOID d)
{
    (void)c; (void)d;
    outer_reg = reg;
    if (r->ExceptionNum == XCPT_BREAKPOINT) { outer_calls++; return XCPT_CONTINUE_EXECUTION; }
    return XCPT_CONTINUE_SEARCH;
}

static jmp_buf env;
static int jumper_unwound, signals_seen;

/* Leaves the raised exception by longjmp; unwound by it. */
static ULONG APIENTRY jumper(PEXCEPTIONREPORTRECORD r, PEXCEPTIONREGISTRATIONRECORD reg, PCONTEXTRECORD c, PVOID d)
{
    (void)reg; (void)c; (void)d;
    if (r->fHandlerFlags & EH_UNWINDING) { jumper_unwound++; return XCPT_CONTINUE_SEARCH; }
    if (r->ExceptionNum == 0xE0000002UL) longjmp(env, 5);
    return XCPT_CONTINUE_SEARCH;
}

static ULONG APIENTRY on_signal(PEXCEPTIONREPORTRECORD r, PEXCEPTIONREGISTRATIONRECORD reg, PCONTEXTRECORD c, PVOID d)
{
    (void)reg; (void)c; (void)d;
    if (r->ExceptionNum == XCPT_SIGNAL && r->cParameters == 1 && r->ExceptionInfo[0] == XCPT_SIGNAL_INTR) {
        signals_seen++;
        return XCPT_CONTINUE_EXECUTION;
    }
    return XCPT_CONTINUE_SEARCH;
}

static HFILE pipe_in, pipe_out;

/* Sends the program a signal while thread 1 reads the pipe, then writes. */
static VOID APIENTRY interrupter(ULONG_PTR pid)
{
    ULONG n;
    DosSleep(100);
    DosSendSignalException((PID)pid, XCPT_SIGNAL_INTR);
    DosSleep(200);
    DosWrite(pipe_out, (PVOID)"late", 4, &n);
}

static void *chain_head(void)
{
    void *head;
    __asm__ volatile("movq %%fs:8, %0; movq (%0), %0" : "=r"(head));
    return head;
}

static void APIENTRY exit_routine(ULONG tc)
{
    say(tc == TC_EXCEPTION ? "we_xcpt_test: the exit list ran with TC_EXCEPTION: ok\n"
                           : "we_xcpt_test: the exit list ran with another code: FAIL\n");
    DosExitList(EXLST_EXIT, 0);
}

/* `raise`: nobody handles it; the exit list runs. */
static int raise_unhandled(void)
{
    EXCEPTIONREPORTRECORD raise;
    DosExitList(EXLST_ADD, exit_routine);
    memset(&raise, 0, sizeof(raise));
    raise.ExceptionNum = 0xE0000003UL;
    DosRaiseException(&raise);
    say("we_xcpt_test: after an unhandled raise: FAIL\n");
    return 0;
}

int main(int argc, char **argv)
{
    EXCEPTIONREGISTRATIONRECORD fix = { 0, fixer }, in = { 0, inner }, out = { 0, outer };
    EXCEPTIONREPORTRECORD raise;
    unsigned long rax, xmm;
    unsigned long sentinel = 0x1122334455667788UL;

    if (argc > 1 && strcmp(argv[1], "raise") == 0) return raise_unhandled();

    check("the records are 16 bytes", sizeof(EXCEPTIONREGISTRATIONRECORD) == 16);
    check("DosSetExceptionHandler", DosSetExceptionHandler(&fix) == NO_ERROR);
    __asm__ volatile("movq %[s], %%xmm7\n\t"
                     "mov $16, %%rax\n\t"
                     "movl $1, (%%rax)\n\t"
                     "movq %%xmm7, %[x]\n\t"
                     : "=a"(rax), [x] "=r"(xmm) : [s] "r"(sentinel) : "xmm7", "memory");
    check("a fault fixed by its handler goes on", fixer_calls == 1 && rax == 42);
    check("the SSE state is kept across the handler", xmm == sentinel);
    check("an access violation is flagged non-continuable", (fixer_flags & EH_NONCONTINUABLE) != 0);

    memset(&raise, 0, sizeof(raise));
    raise.ExceptionNum = 0xE0000001UL;
    raise.cParameters = 2;
    raise.ExceptionInfo[0] = 7;
    raise.ExceptionInfo[1] = 9;
    check("DosRaiseException returns after a continue", DosRaiseException(&raise) == NO_ERROR);
    check("the handler saw its parameters", raised_info0 == 7 && raised_info1 == 9);
    check("DosUnsetExceptionHandler", DosUnsetExceptionHandler(&fix) == NO_ERROR);

    DosSetExceptionHandler(&out);
    DosSetExceptionHandler(&in);
    __asm__ volatile("int3");
    check("a breakpoint passes the inner handler to the outer one", inner_calls == 1 && outer_calls == 1);
    check("DosUnwindException unwinds the inner handler", DosUnwindException(&out, 0, 0) == NO_ERROR && unwound == 1);
    check("DosUnsetExceptionHandler of the outer one", DosUnsetExceptionHandler(&out) == NO_ERROR);

    /* Records off the stack, in the reservation area where there is one
     * (round forty-one), the inner one across two pages. */
    {
        PVOID mem = 0;
        PEXCEPTIONREGISTRATIONRECORD far_out, far_in;
        void *before = chain_head();
        if (DosAllocMem(&mem, 8192, PAG_COMMIT | PAG_READ | PAG_WRITE | WRP_OBJ_AREA) != NO_ERROR)
        {
            say("we_xcpt_test: no reservation area\n");
            DosAllocMem(&mem, 8192, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_ANY);
        }
        far_out = (PEXCEPTIONREGISTRATIONRECORD)mem;
        far_in = (PEXCEPTIONREGISTRATIONRECORD)((char *)mem + 4096 - 8);
        far_out->ExceptionHandler = outer;
        far_in->ExceptionHandler = inner;
        inner_calls = outer_calls = unwound = 0;
        check("DosSetExceptionHandler of records past 4 GB",
              DosSetExceptionHandler(far_out) == NO_ERROR && DosSetExceptionHandler(far_in) == NO_ERROR && chain_head() == far_in);
        {
            PTIB ptib;
            PPIB ppib;
            DosGetInfoBlocks(&ptib, &ppib);
            check("DosGetInfoBlocks leaves the chain alone", chain_head() == far_in && ptib->tib_pexchain == far_in);
        }
        __asm__ volatile("int3");
        check("their handlers are called, with the record", inner_calls == 1 && outer_calls == 1 && outer_reg == far_out);
        check("DosUnwindException to one of them", DosUnwindException(far_out, 0, 0) == NO_ERROR && unwound == 1 && chain_head() == far_out);
        check("DosUnsetExceptionHandler of it", DosUnsetExceptionHandler(far_out) == NO_ERROR && chain_head() == before);
        DosFreeMem(mem);
        check("a record in freed memory is refused",
              DosSetExceptionHandler(far_out) == ERROR_INVALID_PARAMETER && chain_head() == before);
    }

    {
        EXCEPTIONREGISTRATIONRECORD jump = { 0, jumper };
        void *before = chain_head();
        int value = setjmp(env);
        if (value == 0) {
            DosSetExceptionHandler(&jump);
            memset(&raise, 0, sizeof(raise));
            raise.ExceptionNum = 0xE0000002UL;
            DosRaiseException(&raise);
        }
        check("longjmp leaves a handler", value == 5);
        check("longjmp unwinds the handlers registered since setjmp", jumper_unwound == 1 && chain_head() == before);
    }

    {
        EXCEPTIONREGISTRATIONRECORD sig = { 0, on_signal };
        PTIB ptib;
        PPIB ppib;
        ULONG times, pid;
        int i;
        DosGetInfoBlocks(&ptib, &ppib);
        pid = ppib->pib_ulpid;
        DosSetSignalExceptionFocus(TRUE, &times);
        DosSetExceptionHandler(&sig);
        check("DosSendSignalException to itself", DosSendSignalException(pid, XCPT_SIGNAL_INTR) == NO_ERROR);
        for (i = 0; i < 200 && signals_seen < 1; i++) DosSleep(10);
        check("a signal reaches the handler", signals_seen == 1);
        /* Continuing acknowledged the first: a second one is delivered. */
        DosSendSignalException(pid, XCPT_SIGNAL_INTR);
        for (i = 0; i < 200 && signals_seen < 2; i++) DosSleep(10);
        check("a continued signal was acknowledged", signals_seen == 2);
        {
            char got[4] = "";
            ULONG n = 0;
            TID thread;
            APIRET rc;
            DosCreatePipe(&pipe_in, &pipe_out, 256);
            DosCreateThread(&thread, interrupter, pid, 0, 65536);
            rc = DosRead(pipe_in, got, 4, &n);
            check("a read a signal interrupts is made again", rc == NO_ERROR && n == 4 && memcmp(got, "late", 4) == 0 && signals_seen == 3);
            DosWaitThread(&thread, DCWW_WAIT);
            DosClose(pipe_in);
            DosClose(pipe_out);
        }
        DosUnsetExceptionHandler(&sig);
        DosSetSignalExceptionFocus(FALSE, &times);
    }

    {
        EXCEPTIONREGISTRATIONRECORD watch = { 0, watcher };
        PVOID mem = 0;
        volatile char *page;
        char got;
        DosSetExceptionHandler(&watch);
        check("DosAllocMem of two pages", DosAllocMem(&mem, 8192, PAG_COMMIT | PAG_READ | PAG_WRITE) == NO_ERROR);
        page = (volatile char *)mem + 4096;
        page[0] = 'g';
        guard_target = page;
        check("DosSetMem makes a guard page", DosSetMem((PVOID)page, 4096, PAG_READ | PAG_WRITE | PAG_GUARD) == NO_ERROR);
        got = page[0];
        check("a guard page reaches the handler", guard_seen == 1);
        check("searched on, the guard page gives way", got == 'g');
        got = page[0];
        check("the guard is gone after it", guard_seen == 1 && got == 'g');
        __asm__ volatile("cli");
        check("CLI is a privileged instruction, skipped by its handler", privileged_seen == 1);
        DosUnsetExceptionHandler(&watch);
        DosFreeMem(mem);
    }

    {
        char line[48] = "we_xcpt_test: done ";
        char *p = line + strlen(line);
        *p++ = (char)('0' + passed / 10); *p++ = (char)('0' + passed % 10); *p++ = '/';
        *p++ = (char)('0' + total / 10); *p++ = (char)('0' + total % 10); *p++ = '\n'; *p = 0;
        say(line);
    }
    /* No handler left: the program ends as a trap. */
    {
        /* An address the compiler cannot see through. */
        volatile unsigned long where = 16;
        *(volatile int *)where = 1;
    }
    say("we_xcpt_test: after the last fault: FAIL\n");
    return 0;
}
