/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_xcpt_test - a WE program's exception handlers (ADR-0180 addendum,
 * Warpine's own 64-bit layouts): a handler fixes a write to a NULL page
 * and continues, the x87 / SSE state kept across it; a breakpoint passes
 * an inner handler that searches on to an outer one; DosRaiseException
 * with parameters; DosUnwindException unwinds an inner handler; then, with
 * no handler left, a fault ends the program as a trap. Each check prints
 * an ok / FAIL line through DosWrite (unbuffered), then "done N/M". */
#define INCL_DOS
#include <os2.h>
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

static ULONG APIENTRY fixer(PEXCEPTIONREPORTRECORD r, PEXCEPTIONREGISTRATIONRECORD reg, PCONTEXTRECORD c, PVOID d)
{
    (void)reg; (void)d;
    fixer_calls++;
    /* Floating-point work of its own, in the registers the faulting code uses. */
    clobber = clobber * 3.0 + 0.5;
    __asm__ volatile("xorps %%xmm7, %%xmm7" ::: "xmm7");
    if (r->ExceptionNum == XCPT_ACCESS_VIOLATION && r->ExceptionInfo[0] == XCPT_WRITE_ACCESS && r->ExceptionInfo[1] == 16) {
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

static ULONG APIENTRY outer(PEXCEPTIONREPORTRECORD r, PEXCEPTIONREGISTRATIONRECORD reg, PCONTEXTRECORD c, PVOID d)
{
    (void)reg; (void)c; (void)d;
    if (r->ExceptionNum == XCPT_BREAKPOINT) { outer_calls++; return XCPT_CONTINUE_EXECUTION; }
    return XCPT_CONTINUE_SEARCH;
}

int main(void)
{
    EXCEPTIONREGISTRATIONRECORD fix = { 0, fixer }, in = { 0, inner }, out = { 0, outer };
    EXCEPTIONREPORTRECORD raise;
    unsigned long rax, xmm;
    unsigned long sentinel = 0x1122334455667788UL;

    check("the records are 16 bytes", sizeof(EXCEPTIONREGISTRATIONRECORD) == 16);
    check("DosSetExceptionHandler", DosSetExceptionHandler(&fix) == NO_ERROR);
    __asm__ volatile("movq %[s], %%xmm7\n\t"
                     "mov $16, %%rax\n\t"
                     "movl $1, (%%rax)\n\t"
                     "movq %%xmm7, %[x]\n\t"
                     : "=a"(rax), [x] "=r"(xmm) : [s] "r"(sentinel) : "xmm7", "memory");
    check("a fault fixed by its handler goes on", fixer_calls == 1 && rax == 42);
    check("the SSE state is kept across the handler", xmm == sentinel);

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
