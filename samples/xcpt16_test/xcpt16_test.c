/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * xcpt16_test.c - an exception in 16-bit code reaches a 32-bit handler
 * in flat mode (ADR-0110 addendum, 2026-12-09).
 *
 * A few bytes of 16-bit code in the program's own code object run
 * through its tiled code selector (OS/2's tiling: ((flat >> 16) << 3) | 7;
 * the tiles of a code object are code, ADR-0134 addendum): an illegal
 * instruction (UD2), then a 32-bit far return. The handler sees the
 * fault's 16-bit CS in its context record, runs itself with the flat
 * code selector, skips the instruction and continues; the 16-bit code
 * returns to its 32-bit caller.
 *
 * Then 16-bit code writes into a guard page through its tile; the
 * handler sees XCPT_GUARD_PAGE_VIOLATION and passes it on, and the
 * default action (the guard is gone) goes on at the 16-bit instruction
 * with its own segments, so the write lands and the code returns
 * (code review 2026-12-09: it resumed with the flat ones).
 *
 * With "unhandled" nothing handles the illegal instruction: the program
 * ends, and its exit routine runs all the same, as 32-bit code.
 *
 * Prints "xcpt16_test: <check>: ok|FAIL" lines and
 * "xcpt16_test: done <passed>/<total>".
 */
#define INCL_DOS
#define INCL_DOSEXCEPTIONS
#include <os2.h>
#include <string.h>

static int passed = 0, total = 0;
static volatile USHORT fault_cs = 0, handler_cs = 0;
static USHORT flat_code = 0;
static volatile ULONG faults = 0, guards = 0;

static void say(const char *s)
{
    ULONG n;
    DosWrite(1, (PVOID)s, strlen(s), &n);
}

static void check(const char *what, int good)
{
    total++;
    if (good) passed++;
    say("xcpt16_test: ");
    say(what);
    say(good ? ": ok\r\n" : ": FAIL\r\n");
}

USHORT get_cs(void);
#pragma aux get_cs = "mov ax, cs" value [ax];

/* Call the far 16:32 pointer at [eax] (offset, then selector). */
void call_far(void *p);
#pragma aux call_far = "call fword ptr [eax]" parm [eax] modify [eax ebx ecx edx esi edi];

/* Call the far 16:32 pointer at [eax] with ECX, EBX and EDX set. */
void call_far_with(void *p, ULONG cx, ULONG bx, ULONG dx);
#pragma aux call_far_with = "call fword ptr [eax]" parm [eax] [ecx] [ebx] [edx] modify [eax ebx ecx edx esi edi];

/* 16-bit code: PUSH ES; MOV ES, CX; MOV ES:[BX], DL; POP ES; RETFD. */
static void __declspec(naked) poke16(void)
{
    _asm {
        db 0x06
        db 0x8E, 0xC1
        db 0x26, 0x88, 0x17
        db 0x07
        db 0x66, 0xCB
    }
}

/* 16-bit code: UD2, then RETFD (66 CB) back to the 32-bit caller. */
static void __declspec(naked) code16(void)
{
    _asm {
        db 0x0F, 0x0B
        db 0x66, 0xCB
    }
}

static ULONG APIENTRY handler(PEXCEPTIONREPORTRECORD rep, PEXCEPTIONREGISTRATIONRECORD reg,
                              PCONTEXTRECORD ctx, PVOID disp)
{
    (void)reg; (void)disp;
    if (rep->fHandlerFlags & (EH_UNWINDING | EH_EXIT_UNWIND)) return XCPT_CONTINUE_SEARCH;
    if (rep->ExceptionNum == XCPT_GUARD_PAGE_VIOLATION) { guards++; return XCPT_CONTINUE_SEARCH; }
    if (rep->ExceptionNum != XCPT_ILLEGAL_INSTRUCTION) return XCPT_CONTINUE_SEARCH;
    faults++;
    fault_cs = (USHORT)ctx->ctx_SegCs;
    handler_cs = get_cs();
    ctx->ctx_RegEip += 2;           /* past UD2 */
    return XCPT_CONTINUE_EXECUTION;
}

static VOID APIENTRY at_exit(ULONG code)
{
    say(code == TC_EXCEPTION && get_cs() == flat_code ? "xcpt16_test: exit routine: ok\r\n" : "xcpt16_test: exit routine: FAIL\r\n");
    DosExitList(EXLST_EXIT, 0);
}

int main(int argc, char **argv)
{
    EXCEPTIONREGISTRATIONRECORD rec = { 0 };
    struct { ULONG off; USHORT sel; } target;
    ULONG flat = (ULONG)code16;
    USHORT tile = (USHORT)(((flat >> 16) << 3) | 7);
    USHORT flat_cs = get_cs();
    PBYTE page = NULL;
    char buf[48], *p = buf;
    const char *head = "xcpt16_test: done ";
    ULONG n;

    target.off = flat & 0xFFFF;
    target.sel = tile;
    if (argc > 1 && strcmp(argv[1], "unhandled") == 0) {
        flat_code = flat_cs;
        DosExitList(EXLST_ADD, at_exit);
        call_far(&target);
        say("xcpt16_test: went on after the fault: FAIL\r\n");
        return 0;
    }
    rec.ExceptionHandler = (ERR)handler;
    DosSetExceptionHandler(&rec);
    call_far(&target);
    if (DosAllocMem((PPVOID)&page, 4096, PAG_COMMIT | PAG_READ | PAG_WRITE | PAG_GUARD) == 0) {
        flat = (ULONG)poke16;
        target.off = flat & 0xFFFF;
        target.sel = (USHORT)(((flat >> 16) << 3) | 7);
        call_far_with(&target, (((ULONG)page >> 16) << 3) | 7, (ULONG)page & 0xFFFF, 0x5A);
    }
    DosUnsetExceptionHandler(&rec);

    check("the 16-bit code ran on and came back", get_cs() == flat_cs);
    check("one illegal instruction reached the handler", faults == 1);
    check("the context record has the 16-bit code's selector", fault_cs == tile);
    check("the handler ran with the flat code selector", handler_cs == flat_cs);
    check("a guard page touched from 16-bit code reached the handler", guards == 1);
    check("going on by default wrote the byte and came back", page != NULL && page[0] == 0x5A && get_cs() == flat_cs);

    while (*head) *p++ = *head++;
    n = passed; *p++ = (char)('0' + n % 10);
    *p++ = '/';
    n = total; *p++ = (char)('0' + n % 10);
    *p++ = '\r'; *p++ = '\n'; *p = 0;
    say(buf);
    return passed == total ? 0 : 1;
}
