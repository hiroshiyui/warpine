/* SPDX-License-Identifier: GPL-3.0-or-later */
/* samples/we_hello - the first WE program (Warpine's 64-bit format,
 * ADR-0179 / ADR-0180), built by GCC or clang with -m64 and linked with
 * `lx-link --we`. It checks what a 64-bit program relies on and prints an
 * ok or FAIL line for each:
 *   - the types: ULONG 32-bit, pointers and ULONG_PTR 64-bit;
 *   - a table of pointers (8-byte fixups) and code calling through it;
 *   - 64-bit arithmetic in registers;
 *   - its arguments (run with "one two");
 *   - files: DosOpen (its EA buffer NULL), DosWrite, DosRead, DosClose,
 *     DosDelete; DosQuerySysInfo, DosGetDateTime, DosSleep (the calls of
 *     the generated table, src/loader/we_calls.rs);
 *   - DosGetInfoBlocks: the 64-bit TIB and PIB (thread 1, the process's
 *     id, its command line, the stack around a local);
 *   - DosAllocMem: its address in the program's 8-byte place;
 *   - DosCreateThread: a second WE thread (its parameter in RDI, its own
 *     TIB, its stack growing), DosWaitThread;
 *   - DosExitList: an exit routine, called with the termination code when
 *     the program ends, which prints a line and goes on (EXLST_EXIT);
 *   - the SDK's C runtime as x86-64 code: printf, snprintf, malloc, free,
 *     setjmp / longjmp;
 *   - messages: DosInsertMessage and DosGetMessage (its bound we_hello.msg)
 *     with tables of strings;
 *   - DosWrite's result and count, and DosExit's code (it ends with 7).
 * Run with "high", it allocates memory above 4 GB (OBJ_ANY, ADR-0187) and
 * passes it to calls.
 * Run with "deep" (as we_deep.exe, linked with --stack 1M --stack-commit
 * 64K), it checks its stack's size, its committed top and deep recursion.
 * Run with "startapp" (by we_exec_lx.exe through WinStartApp), it writes
 * C:\\WESTART.TXT and ends.
 * Run with "child" (by we_exec_lx.exe, ADR-0180 addendum), it starts
 * we_exec_lx.exe beside it, a 32-bit LX program, as its grandchild and
 * ends with 9 when that ended with 11.
 * Open Watcom builds no 64-bit code, so only GCC and clang build it. */
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <setjmp.h>
#include <math.h>
#include <inttypes.h>
#include <fenv.h>

static ULONG written_total;

static void out(PCSZ s)
{
    ULONG n = 0, len = 0, w = 0;
    while (s[len]) len++;
    APIRET rc = DosWrite(1, (PVOID)s, len, &w);
    if (rc == NO_ERROR && w == len) n = w;
    written_total += n;
}

static void check(const char *what, int ok)
{
    out(ok ? "ok   " : "FAIL ");
    out(what);
    out("\r\n");
}

static int twice(int x) { return 2 * x; }
static int thrice(int x) { return 3 * x; }
/* Pointers in data: each an R_X86_64_64, an 8-byte fixup. */
static int (*const table[])(int) = { twice, thrice };
static const char *const words[] = { "zero", "one", "two" };

static int same(const char *a, const char *b)
{
    while (*a && *a == *b) a++, b++;
    return *a == *b;
}

/* A file written, read back and deleted. */
static int file_round_trip(void)
{
    static const char name[] = "WEHELLO.TMP";
    static const char text[] = "a WE program's file";
    HFILE hf = 0;
    ULONG action = 0, n = 0;
    char back[sizeof text] = {0};
    if (DosOpen(name, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) != NO_ERROR) return 0;
    int ok = DosWrite(hf, (PVOID)text, sizeof text - 1, &n) == NO_ERROR && n == sizeof text - 1;
    ok &= DosClose(hf) == NO_ERROR;
    ok &= DosOpen(name, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW,
                  OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR;
    ok &= DosRead(hf, back, sizeof back - 1, &n) == NO_ERROR && n == sizeof text - 1 && same(back, text);
    ok &= DosClose(hf) == NO_ERROR;
    ok &= DosDelete(name) == NO_ERROR;
    return ok;
}

static volatile ULONG thread_result, thread_id;

/* A second thread: its parameter doubled, its thread ID from its TIB, 8 KB
   of its stack touched. */
static void APIENTRY worker(ULONG_PTR arg)
{
    PTIB tib;
    PPIB pib;
    volatile char room[8192];
    for (unsigned i = 0; i < sizeof room; i += 512) room[i] = (char)i;
    if (DosGetInfoBlocks(&tib, &pib) == NO_ERROR) thread_id = tib->tib_ptib2->tib2_ultid;
    thread_result = arg * 2 + (room[sizeof room - 512] == (char)(sizeof room - 512) ? 0 : 1);
}

/* A thread whose parameter is a pointer (ADR-0214): the word it names,
   doubled in place. */
static void APIENTRY pointed(ULONG_PTR arg)
{
    volatile ULONG *word = (volatile ULONG *)arg;
    *word *= 2;
}

/* A thread given `word`'s address: TRUE when it found 21 there and left 42. */
static int thread_doubles(ULONG *word)
{
    TID tid = 0;
    *word = 21;
    return DosCreateThread(&tid, pointed, (ULONG_PTR)word, 0, 65536) == NO_ERROR
        && DosWaitThread(&tid, DCWW_WAIT) == NO_ERROR && *word == 42;
}

/* The exit routine: its line, then the next routine (or the end). */
static void APIENTRY at_exit(ULONG termination)
{
    char line[64];
    ULONG n;
    int len = snprintf(line, sizeof line, "we_hello: exit routine, termination code %lu\r\n", (unsigned long)termination);
    DosWrite(1, line, (ULONG)len, &n);
    DosExitList(EXLST_EXIT, NULL);
}

static jmp_buf jump_buf;

static void jump_back(void)
{
    longjmp(jump_buf, 42);
}

/* Child mode: a WE program starting a 32-bit one beside it. */
static int run_child(void)
{
    PTIB tib;
    PPIB pib;
    char path[CCHMAXPATH], block[CCHMAXPATH + 16], fail[64];
    RESULTCODES res;
    if (DosGetInfoBlocks(&tib, &pib) != NO_ERROR
        || DosQueryModuleName(pib->pib_hmte, sizeof path, path) != NO_ERROR) return 1;
    char *slash = strrchr(path, '\\');
    if (!slash) return 1;
    strcpy(slash + 1, "WE_EXEC_LX.EXE");
    memset(block, 0, sizeof block);
    strcpy(block, path);
    strcpy(block + strlen(path) + 1, "grandchild");
    if (DosExecPgm(fail, sizeof fail, EXEC_SYNC, block, NULL, &res, path) != NO_ERROR) return 2;
    printf("we_hello: child, its LX grandchild ended with %lu\n", (unsigned long)res.codeResult);
    return res.codeResult == 11 ? 9 : 3;
}

/* The server end of "high"'s message pipe: it reads the client's
 * transaction and replies (ADR-0213 stage 2). */
static HPIPE pipe_server;
static void APIENTRY pipe_reply(ULONG_PTR unused)
{
    char ask[16];
    ULONG n = 0;
    (void)unused;
    if (DosRead(pipe_server, ask, sizeof ask, &n) == NO_ERROR && n == 3 && memcmp(ask, "ask", 3) == 0)
        DosWrite(pipe_server, "reply", 5, &n);
}

/* The server of "high"'s DosCallNPipe: a blocking instance that waits
 * for the call's client, reads its question and answers. */
static HPIPE call_server;
static void APIENTRY call_reply(ULONG_PTR unused)
{
    char q[16];
    ULONG n = 0;
    (void)unused;
    if (DosConnectNPipe(call_server) == NO_ERROR && DosRead(call_server, q, sizeof q, &n) == NO_ERROR && n == 1 && q[0] == 'q')
        DosWrite(call_server, "answer", 6, &n);
}

/* "listed" mode (round fourteen W1's review): started by "high" with its
 * argument block and environment past 4 GB; its exit code says what it
 * got. It starts nothing. */
static int run_listed(int argc, char **argv)
{
    PSZ value = NULL;
    int args = argc == 3 && same(argv[2], "second-string");
    int env = DosScanEnv("WE_LISTED", &value) == NO_ERROR && value && same(value, "second");
    return args && env ? 7 : args ? 5 : 3;
}

/* WinStartApp mode: leave a mark the starter waits for. */
static int run_startapp(void)
{
    static const char text[] = "started by WinStartApp";
    HFILE hf;
    ULONG action, n;
    if (DosOpen("C:\\WESTART.TXT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL) != NO_ERROR) return 1;
    DosWrite(hf, (PVOID)text, sizeof text - 1, &n);
    DosClose(hf);
    return 0;
}

/* Recursion through `depth` frames of 4 KB each, touching every one. */
static int deep(int depth)
{
    volatile char frame[4096];
    frame[0] = (char)depth;
    frame[sizeof frame - 1] = (char)depth;
    if (depth == 0) return frame[0];
    return deep(depth - 1) + frame[sizeof frame - 1] - (char)depth;
}

/* Run with "high" (ADR-0187): DosAllocMem(OBJ_ANY) gives memory above 4 GB,
 * which the program uses and passes to calls (a file name, a buffer
 * written and read back, DosQueryMem, a guard page there); low memory
 * stays below 4 GB. */
static ULONG high_guard_seen;

static ULONG APIENTRY high_guard(PEXCEPTIONREPORTRECORD r, PEXCEPTIONREGISTRATIONRECORD reg, PCONTEXTRECORD c, PVOID d)
{
    (void)reg; (void)c; (void)d;
    if (r->ExceptionNum == XCPT_GUARD_PAGE_VIOLATION && r->ExceptionInfo[1] >= 0x100000000UL) high_guard_seen++;
    return XCPT_CONTINUE_SEARCH;
}

static int run_high(void)
{
    PVOID high = 0, low = 0;
    ULONG cb = 0x3000, flags = 0, n = 0, action = 0;
    HFILE hf;
    EXCEPTIONREGISTRATIONRECORD rec = { 0, high_guard };
    /* A host that gives no high memory (WARPINE_HIGH_MEMORY=off, or one
     * refusing the reservation): OBJ_ANY allocates below 4 GB. */
    APIRET rc = DosAllocMem(&high, 0x10000, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_ANY);
    if (rc == NO_ERROR && (ULONG_PTR)high < 0x100000000UL) {
        printf("skip high memory: none to be had\n");
        DosFreeMem(high);
        return 0;
    }
    check("DosAllocMem(OBJ_ANY) above 4 GB", rc == NO_ERROR && (ULONG_PTR)high >= 0x100000000UL);
    check("DosAllocMem without OBJ_ANY below 4 GB",
          DosAllocMem(&low, 0x1000, PAG_COMMIT | PAG_READ | PAG_WRITE) == NO_ERROR && (ULONG_PTR)low < 0x100000000UL);
    /* A thread's parameter is pointer-sized (ADR-0214): here one into the
     * pool's window, below one into the area. */
    int window_thread = thread_doubles((ULONG *)high);
    char *h = (char *)high;
    memset(h, 'h', 0x10000);
    check("high memory is the program's", h[0] == 'h' && h[0xFFFF] == 'h');
    strcpy(h, "C:\\WEHIGH.TXT");
    strcpy(h + 0x100, "written from above 4 GB");
    check("DosOpen of a name above 4 GB", DosOpen(h, &hf, &action, 0, FILE_NORMAL,
          OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS, OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR);
    check("DosWrite from above 4 GB", DosWrite(hf, h + 0x100, 23, &n) == NO_ERROR && n == 23);
    DosSetFilePtr(hf, 0, FILE_BEGIN, &n);
    check("DosRead into above 4 GB", DosRead(hf, h + 0x200, 23, &n) == NO_ERROR && n == 23 && memcmp(h + 0x200, h + 0x100, 23) == 0);
    DosClose(hf);
    DosDelete(h);
    check("DosQueryMem above 4 GB", DosQueryMem(h + 0x1000, &cb, &flags) == NO_ERROR && (flags & PAG_COMMIT) && cb == 0x3000);
    DosSetExceptionHandler(&rec);
    check("DosSetMem makes a guard page above 4 GB", DosSetMem(h + 0x4000, 0x1000, PAG_READ | PAG_WRITE | PAG_GUARD) == NO_ERROR);
    h[0x4000] = 'g';
    check("a guard page above 4 GB reaches the handler", high_guard_seen == 1 && h[0x4000] == 'g');
    DosUnsetExceptionHandler(&rec);
    check("DosFreeMem above 4 GB", DosFreeMem(high) == NO_ERROR && DosFreeMem(low) == NO_ERROR);
    /* One refusal rule (ADR-0213 addendum): a pointer past 4 GB that is no
     * memory fails as the handler fails one below 4 GB, after the checks
     * it makes first; it does not hide a bad handle or level. */
    {
        PVOID nowhere = (PVOID)0x700000000000UL;
        HDIR nodir = HDIR_CREATE;
        ULONG one = 1, got = 0, state = 0;
        AVAILDATA avail;
        check("a buffer that is no memory does not hide a bad handle", DosRead(0xFFF0, nowhere, 4, &got) == ERROR_INVALID_HANDLE);
        check("nor a bad level", DosFindFirst("C:\\*", &nodir, FILE_NORMAL, nowhere, 64, &one, 99) == ERROR_INVALID_LEVEL);
        check("nor a handle that is no pipe's", DosPeekNPipe(0xFFF0, nowhere, 4, &got, &avail, &state) == ERROR_BAD_PIPE);
        check("DosFreeMem of an address that is no block", DosFreeMem(nowhere) == ERROR_INVALID_ADDRESS);
    }
    /* More than 2 GB (ADR-0203 addendum, the larger pool): 2.25 GB
     * reserved, its last page committed and written, then freed. */
    PVOID big = 0;
    ULONG bigsize = 0x90000000UL;
    check("DosAllocMem(OBJ_ANY) reserves 2.25 GB",
          DosAllocMem(&big, bigsize, PAG_READ | PAG_WRITE | OBJ_ANY) == NO_ERROR && (ULONG_PTR)big >= 0x100000000UL);
    char *last = (char *)big + bigsize - 0x1000;
    check("its last page committed and written",
          big && DosSetMem(last, 0x1000, PAG_COMMIT | PAG_READ | PAG_WRITE) == NO_ERROR && (last[0] = 'z', last[0xFFF] = 'z', last[0] == 'z'));
    /* OBJ_ANY goes on in the reservation area when the pool has no room
     * (ADR-0213 addendum 2026-12-22): 1 GB more does not fit beside the
     * 2.25 GB and lies at 512 GB and up, a tiled block is not given there,
     * and what fits is still the pool's. A process with the pool alone has
     * no memory for it. Not with WARPINE_HIGH_MEMORY=area, where OBJ_ANY is
     * the area first, for tests. */
    if (big && (ULONG_PTR)big < 0x8000000000UL) {
        PVOID more = 0, tiled = 0, fits = 0;
        int have_area = DosAllocMem(&fits, 0x1000, PAG_READ | WRP_OBJ_AREA) == NO_ERROR;
        if (have_area) DosFreeMem(fits);
        rc = DosAllocMem(&more, 0x40000000UL, PAG_READ | PAG_WRITE | OBJ_ANY);
        if (have_area) {
            char *m = (char *)more + 0x3FFFF000UL;
            check("DosAllocMem(OBJ_ANY) with the pool full goes on in the area",
                  rc == NO_ERROR && (ULONG_PTR)more >= 0x8000000000UL);
            check("its last page committed, written and taken by a call",
                  rc == NO_ERROR && DosSetMem(m, 0x1000, PAG_COMMIT | PAG_READ | PAG_WRITE) == NO_ERROR
                  && (strcpy(m, "C:\\"), DosQueryPathInfo(m, FIL_STANDARD, m + 0x100, sizeof(FILESTATUS3))) == NO_ERROR
                  && (((FILESTATUS3 *)(m + 0x100))->attrFile & FILE_DIRECTORY));
            check("DosFreeMem of it", rc == NO_ERROR && DosFreeMem(more) == NO_ERROR);
        } else {
            check("DosAllocMem(OBJ_ANY) with the pool full and no area is ERROR_NOT_ENOUGH_MEMORY",
                  rc == ERROR_NOT_ENOUGH_MEMORY && more == 0);
        }
        check("a tiled block stays out of the area",
              DosAllocMem(&tiled, 0x40000000UL, PAG_READ | PAG_WRITE | OBJ_ANY | OBJ_TILE) == ERROR_NOT_ENOUGH_MEMORY && tiled == 0);
        check("and the pool still gives what fits",
              DosAllocMem(&fits, 0x10000, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_ANY) == NO_ERROR
              && (ULONG_PTR)fits >= 0x100000000UL && (ULONG_PTR)fits < 0x8000000000UL && DosFreeMem(fits) == NO_ERROR);
    }
    /* Memory past 4 GB of guest memory (ADR-0203 addendum, stage 4): a
     * program can ask for it by name, WRP_OBJ_AREA, and it lies in the
     * reservation area from 512 GB (ADR-0210); the program uses it,
     * DosQueryMem and DosSetMem reach it, a guard page there reaches the
     * handler, and a call not converted yet refuses a pointer into it. */
    PVOID ext = 0;
    ULONG extsize = 0x40000000UL, info = 0;
    /* The pool alone (WARPINE_HIGH_MEMORY=pool, or a host refusing the
     * region past 4 GB): there is no area to give it from. */
    rc = DosAllocMem(&ext, extsize, PAG_COMMIT | PAG_READ | PAG_WRITE | WRP_OBJ_AREA);
    if (rc == ERROR_NOT_ENOUGH_MEMORY) {
        printf("skip memory past 4 GB: none to be had\n");
        check("DosFreeMem of the 2.25 GB", big && DosFreeMem(big) == NO_ERROR);
        return 0;
    }
    check("DosAllocMem(WRP_OBJ_AREA) lies at 512 GB and up", rc == NO_ERROR && (ULONG_PTR)ext >= 0x8000000000UL);
    check("DosCreateThread hands a thread a pointer past 4 GB, whole",
          window_thread && ext && thread_doubles((ULONG *)ext + 1));
    /* The two calls the boundary serves itself write their results there
     * too (review of round thirty-eight: both refused the place). */
    {
        PTID ptid = (PTID)ext;
        ULONG_PTR *blocks = (ULONG_PTR *)ext + 1;
        PTIB tib = 0;
        PPIB pib = 0;
        static ULONG word;
        word = 21;
        check("DosCreateThread writes the thread's number past 4 GB", ext
              && DosCreateThread(ptid, pointed, (ULONG_PTR)&word, 0, 65536) == NO_ERROR && *ptid > 1
              && DosWaitThread(ptid, DCWW_WAIT) == NO_ERROR && word == 42);
        check("DosGetInfoBlocks writes both addresses past 4 GB", ext
              && DosGetInfoBlocks((PTIB *)blocks, (PPIB *)(blocks + 1)) == NO_ERROR && DosGetInfoBlocks(&tib, &pib) == NO_ERROR
              && blocks[0] == (ULONG_PTR)tib && blocks[1] == (ULONG_PTR)pib);
    }
    char *e = (char *)ext;
    if (e) { e[0] = 'e'; e[extsize - 1] = 'e'; }
    check("memory past 4 GB is the program's", e && e[0] == 'e' && e[extsize - 1] == 'e');
    cb = 0x10000;
    check("DosQueryMem past 4 GB", e && DosQueryMem(e + 0x2000, &cb, &flags) == NO_ERROR && (flags & PAG_COMMIT) && cb == 0x10000);
    DosSetExceptionHandler(&rec);
    check("DosSetMem makes a guard page past 4 GB", e && DosSetMem(e + 0x5000, 0x1000, PAG_READ | PAG_WRITE | PAG_GUARD) == NO_ERROR);
    if (e) e[0x5000] = 'g';
    check("a guard page past 4 GB reaches the handler", high_guard_seen == 2 && e && e[0x5000] == 'g');
    DosUnsetExceptionHandler(&rec);
    /* DosWrite and DosRead with buffers past 4 GB (ADR-0203 addendum,
     * stage 3's first calls): 1.5 MB, past Warpine's 1 MB chunk. */
    ULONG io = 0x180000, k;
    if (e) for (k = 0; k < io; k++) e[0x100000 + k] = (char)(k % 251);
    check("DosWrite from past 4 GB", e && DosOpen("C:\\WEEXT.TXT", &hf, &action, 0, FILE_NORMAL,
          OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS, OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR
          && DosWrite(hf, e + 0x100000, io, &n) == NO_ERROR && n == io);
    DosSetFilePtr(hf, 0, FILE_BEGIN, &n);
    check("DosRead into past 4 GB", e && DosRead(hf, e + 0x400000, io, &n) == NO_ERROR && n == io
          && memcmp(e + 0x400000, e + 0x100000, io) == 0);
    /* A buffer past 4 GB the program may not write: the read takes
     * nothing from the file (ADR-0193 rule 6). */
    ULONG pos = 1;
    DosSetFilePtr(hf, 0, FILE_BEGIN, &n);
    check("DosRead into a decommitted page past 4 GB takes nothing",
          e && DosSetMem(e + 0x30000, 0x1000, PAG_DECOMMIT) == NO_ERROR
          && DosRead(hf, e + 0x30000, 4, &n) == ERROR_INVALID_PARAMETER
          && DosSetFilePtr(hf, 0, FILE_CURRENT, &pos) == NO_ERROR && pos == 0);
    DosClose(hf);
    DosDelete("C:\\WEEXT.TXT");
    /* The first registry call that takes a pointer past 4 GB whole. */
    DosQuerySysInfo(QSV_MAX_PATH_LENGTH, QSV_MAX_PATH_LENGTH, &info, sizeof info);
    check("DosQuerySysInfo writes past 4 GB",
          e && DosQuerySysInfo(QSV_MAX_PATH_LENGTH, QSV_MAX_PATH_LENGTH, e + 0x8000, sizeof info) == NO_ERROR
          && info != 0 && *(ULONG *)(e + 0x8000) == info);
    /* Calls whose strings and buffers the generated marks copy below 4 GB
     * for the call (ADR-0210 stage 6): a name past 4 GB to DosOpen and
     * DosDelete, a FILESTATUS3 there filled by DosQueryPathInfo. */
    char *name = e ? e + 0xA000 : 0;
    if (name) memcpy(name, "C:\\WEMARK.TXT", 14);
    check("DosOpen takes a name past 4 GB", name && DosOpen(name, &hf, &action, 0, FILE_NORMAL,
          OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS, OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR
          && DosWrite(hf, "marks", 5, &n) == NO_ERROR && DosClose(hf) == NO_ERROR);
    check("DosQueryPathInfo fills a buffer past 4 GB", name
          && DosQueryPathInfo(name, FIL_STANDARD, e + 0xB000, sizeof(FILESTATUS3)) == NO_ERROR
          && ((PFILESTATUS3)(e + 0xB000))->cbFile == 5);
    check("DosDelete takes a name past 4 GB", name && DosDelete(name) == NO_ERROR
          && DosQueryPathInfo("C:\\WEMARK.TXT", FIL_STANDARD, e + 0xB000, sizeof(FILESTATUS3)) != NO_ERROR);
    /* Pointers to data of a size their type gives (the marks' second
     * slice): a DATETIME past 4 GB filled, DosOpen's handle and action
     * written there (the handle's place across two pages), two ULONGs of
     * one call. A buffer whose length no mark gives is still refused. */
    PDATETIME pdt = (PDATETIME)(e + 0x9000);
    check("DosGetDateTime fills a DATETIME past 4 GB", e && DosGetDateTime(pdt) == NO_ERROR
          && pdt->month >= 1 && pdt->month <= 12 && pdt->year >= 2026 && pdt->hours < 24);
    PHFILE phf = (PHFILE)(e + 0xCFFE);
    PULONG pact = (PULONG)(e + 0xD100);
    if (e) { *phf = 0; *pact = 99; e[0xD002] = '!'; }
    check("DosOpen writes its handle and action past 4 GB", e
          && DosOpen("C:\\WEFIXED.TXT", phf, pact, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                     OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR
          && *phf != 0 && (*pact == FILE_CREATED || *pact == FILE_TRUNCATED) && e[0xD002] == '!'
          && DosClose(*phf) == NO_ERROR && DosDelete("C:\\WEFIXED.TXT") == NO_ERROR);
    PULONG pdisk = (PULONG)(e + 0xE000);
    check("DosQueryCurrentDisk writes two values past 4 GB", e && DosQueryCurrentDisk(pdisk, pdisk + 1) == NO_ERROR
          && pdisk[0] >= 1 && pdisk[0] <= 26 && (pdisk[1] & (1u << (pdisk[0] - 1))));
    /* More of the calls with a named buffer: the drive's allocation, a
     * file found on a path (two names and the result past 4 GB), a file's
     * status set from one read there. */
    PFSALLOCATE pfs = (PFSALLOCATE)(e + 0xF000);
    check("DosQueryFSInfo fills a buffer past 4 GB", e
          && DosQueryFSInfo(3, FSIL_ALLOC, pfs, sizeof(FSALLOCATE)) == NO_ERROR && pfs->cbSector != 0 && pfs->cUnit != 0);
    char *dirs = e ? e + 0xF100 : 0, *want = e ? e + 0xF200 : 0, *found = e ? e + 0xF300 : 0;
    if (e) { memcpy(dirs, "C:\\NOWHERE;C:\\", 15); memcpy(want, "WESET.TXT", 10); found[0] = 0; }
    check("DosSearchPath with its names and result past 4 GB", e
          && DosOpen("C:\\WESET.TXT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                     OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR && DosClose(hf) == NO_ERROR
          && DosSearchPath(0, dirs, want, (PBYTE)found, 260) == NO_ERROR && same(found, "C:\\WESET.TXT"));
    PFILESTATUS3 pst = (PFILESTATUS3)(e + 0xF400);
    check("DosSetPathInfo takes a status past 4 GB", e
          && DosQueryPathInfo("C:\\WESET.TXT", FIL_STANDARD, pst, sizeof(FILESTATUS3)) == NO_ERROR
          && (pst->attrFile |= FILE_READONLY, DosSetPathInfo("C:\\WESET.TXT", FIL_STANDARD, pst, sizeof(FILESTATUS3), 0)) == NO_ERROR
          && DosQueryPathInfo("C:\\WESET.TXT", FIL_STANDARD, e + 0xF500, sizeof(FILESTATUS3)) == NO_ERROR
          && (((PFILESTATUS3)(e + 0xF500))->attrFile & FILE_READONLY)
          && (pst->attrFile &= ~FILE_READONLY, DosSetPathInfo("C:\\WESET.TXT", FIL_STANDARD, pst, sizeof(FILESTATUS3), 0)) == NO_ERROR
          && DosDelete("C:\\WESET.TXT") == NO_ERROR);
    /* Asynchronous I/O on memory above 4 GB (WrpIoStart, ADR-0246): a write from the reservation area, reads into the pool's
     * memory and into the area across two pages. */
    {
        HIOQ q = 0;
        WRPIOREQUEST req[2];
        WRPIORESULT got[2];
        ULONG k = 0, m = 0, done = 0;
        char *src = e ? e + 0x10000 : 0, *dst = e ? e + 0x11FFD : 0;
        int okay = e && WrpIoOpenQueue(&q, 4, 0) == NO_ERROR
                   && DosOpen("C:\\WEAIO.TXT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                              OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR;
        memset(req, 0, sizeof(req));
        if (okay) memcpy(src, "async past 4 GB", 15);
        req[0].cb = sizeof(req[0]); req[0].ulOp = WRPIO_WRITE; req[0].hHandle = hf; req[0].cbBuffer = 15;
        req[0].pBuffer = src; req[0].ulTag = (ULONG_PTR)src;
        okay = okay && WrpIoStart(q, req, 1, &m) == NO_ERROR && m == 1
               && WrpIoCollect(q, got, 1, &m, 5000) == NO_ERROR && m == 1 && got[0].ulResult == NO_ERROR && got[0].cbDone == 15;
        check("WrpIoStart writes from a buffer past 4 GB", okay);
        check("its tag is a pointer past 4 GB", okay && (char *)got[0].ulTag == src);
        req[0].ulOp = WRPIO_READ; req[0].pBuffer = last; req[0].ulTag = 2;
        req[1] = req[0];
        req[1].pBuffer = dst; req[1].ulTag = 3;
        if (okay) { last[15] = '!'; dst[15] = '!'; }
        okay = okay && WrpIoStart(q, req, 2, &m) == NO_ERROR && m == 2;
        while (okay && k < 2 && WrpIoCollect(q, got + k, 2 - k, &m, 5000) == NO_ERROR) k += m;
        for (m = 0; m < k; m++) done += got[m].ulResult == NO_ERROR && got[m].cbDone == 15;
        check("and reads into the pool's memory and the area's", okay && done == 2
              && memcmp(last, "async past 4 GB", 15) == 0 && last[15] == '!'
              && memcmp(dst, "async past 4 GB", 15) == 0 && dst[15] == '!');
        if (q) WrpIoCloseQueue(q);
        if (hf) { DosClose(hf); DosDelete("C:\\WEAIO.TXT"); }
    }
    {   /* The large files' own names, their LONGLONG one argument. */
        HFILE hf = 0;
        ULONG action = 0;
        LONGLONG *at = e ? (LONGLONG *)(e + 0x12000) : 0;
        const LONGLONG five_gb = 5LL << 30;
        int okay = e && DosOpenL("C:\\WELARGE.TMP", &hf, &action, five_gb, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                                 OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR;
        check("DosOpenL makes a file of 5 GB, whose end DosSetFilePtrL tells past 4 GB",
              okay && DosSetFilePtrL(hf, 0, FILE_END, at) == NO_ERROR && *at == five_gb
              && DosSetFilePtrL(hf, -five_gb - 1, FILE_CURRENT, at) == ERROR_NEGATIVE_SEEK && *at == five_gb);
        check("DosSetFileSizeL sets a size past 4 GB",
              okay && DosSetFileSizeL(hf, five_gb + 7) == NO_ERROR && DosSetFilePtrL(hf, 0, FILE_END, at) == NO_ERROR && *at == five_gb + 7
              && DosSetFileSizeL(hf, -1) == ERROR_INVALID_PARAMETER);
        if (hf) { DosClose(hf); DosDelete("C:\\WELARGE.TMP"); }
    }
    {   /* The same on a protected handle, its lock ID asked for. */
        HFILE hf = 0;
        ULONG action = 0;
        FHLOCK lock = 0;
        LONGLONG at = 0;
        int okay = DosProtectOpenL("C:\\WELARGE.TMP", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                                   OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE | OPEN_FLAGS_PROTECTED_HANDLE, NULL, &lock) == NO_ERROR;
        check("DosProtectSetFileSizeL and DosProtectSetFilePtrL want the handle's lock ID",
              okay && DosProtectSetFileSizeL(hf, 6LL << 30, lock) == NO_ERROR && DosProtectSetFilePtrL(hf, 0, FILE_END, &at, lock) == NO_ERROR
              && at == 6LL << 30 && DosProtectSetFilePtrL(hf, 0, FILE_END, &at, lock + 1) != NO_ERROR && DosSetFileSizeL(hf, 1) != NO_ERROR);
        if (hf) { DosProtectClose(hf, lock); DosDelete("C:\\WELARGE.TMP"); }
    }
    n = 64;
    /* Refused until round nineteen: no mark gives this buffer a length,
     * and the call now takes it where it is, sized by its length's place. */
    if (e) memset(e + 0x9100, 0x5A, 64);
    check("DosQueryCurrentDir fills its buffer past 4 GB, as long as its length says",
          e && DosQueryCurrentDir(0, (PBYTE)(e + 0x9100), &n) == NO_ERROR && n < 64
          && e[0x9100 + n] == 0 && (unsigned char)e[0x9101 + n] == 0x5A);
    /* Arrays past 4 GB (round fourteen W1): DosQueryCp's code pages, a
     * mux-wait semaphore's records given and queried there with the
     * count there too, and a file lock set and released through FILELOCKs
     * there (they were refused). */
    PULONG cps = e ? (PULONG)(e + 0xF600) : 0, pcps = e ? (PULONG)(e + 0xF640) : 0;
    check("DosQueryCp fills an array past 4 GB", e
          && DosQueryCp(3 * sizeof(ULONG), cps, pcps) == NO_ERROR && *pcps >= sizeof(ULONG) && cps[0] != 0);
    {
        HEV ev[2] = { 0, 0 };
        HMUX mux = 0;
        ULONG user = 0;
        PSEMRECORD recs = e ? (PSEMRECORD)(e + 0xF700) : 0, got = e ? (PSEMRECORD)(e + 0xF780) : 0;
        PULONG pc = e ? (PULONG)(e + 0xF800) : 0, pattr = e ? (PULONG)(e + 0xF804) : 0;
        int okay = e && DosCreateEventSem(NULL, &ev[0], 0, FALSE) == NO_ERROR && DosCreateEventSem(NULL, &ev[1], 0, FALSE) == NO_ERROR;
        if (okay) { recs[0].hsemCur = ev[0]; recs[0].ulUser = 11; recs[1].hsemCur = ev[1]; recs[1].ulUser = 22; }
        check("DosCreateMuxWaitSem takes its records past 4 GB",
              okay && DosCreateMuxWaitSem(NULL, &mux, 2, recs, DCMW_WAIT_ANY) == NO_ERROR
              && DosPostEventSem(ev[1]) == NO_ERROR && DosWaitMuxWaitSem(mux, 1000, &user) == NO_ERROR && user == 22);
        if (okay) { *pc = 2; memset(got, 0, 2 * sizeof(SEMRECORD)); }
        check("DosQueryMuxWaitSem writes them there, its count read there", okay && mux
              && DosQueryMuxWaitSem(mux, pc, got, pattr) == NO_ERROR && *pc == 2
              && got[0].hsemCur == ev[0] && got[0].ulUser == 11 && got[1].hsemCur == ev[1] && got[1].ulUser == 22
              && (*pattr & DCMW_WAIT_ANY));
        if (mux) DosCloseMuxWaitSem(mux);
        if (ev[0]) DosCloseEventSem(ev[0]);
        if (ev[1]) DosCloseEventSem(ev[1]);
    }
    /* The lock holds: another handle's lock of the range fails until it is
     * released through the same FILELOCK. */
    {
        PFILELOCK pfl = e ? (PFILELOCK)(e + 0xF900) : 0;
        FILELOCK low = { 2, 4 };
        HFILE other = 0;
        if (e) { pfl->lOffset = 0; pfl->lRange = 10; }
        int okay = e && DosOpen("C:\\WELOCK.TXT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                                OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR
                   && DosWrite(hf, "0123456789ab", 12, &n) == NO_ERROR
                   && DosOpen("C:\\WELOCK.TXT", &other, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
                              OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR;
        check("DosSetFileLocks takes FILELOCKs past 4 GB, the lock held",
              okay && DosSetFileLocks(hf, NULL, pfl, 0, 0) == NO_ERROR
              && DosSetFileLocks(other, NULL, &low, 0, 0) == ERROR_LOCK_VIOLATION
              && DosSetFileLocks(hf, pfl, NULL, 0, 0) == NO_ERROR
              && DosSetFileLocks(other, NULL, &low, 0, 0) == NO_ERROR && DosSetFileLocks(other, &low, NULL, 0, 0) == NO_ERROR);
        if (other) DosClose(other);
        if (hf) DosClose(hf);
        if (e) DosDelete("C:\\WELOCK.TXT");
    }
    /* DosExecPgm with its argument block and environment past 4 GB: both
     * whole past their first NUL (the review of round fourteen). */
    {
        PTIB tib;
        PPIB pib;
        RESULTCODES res = { 0, 0 };
        char fail[64], path[CCHMAXPATH], *block = e ? e + 0xFB00 : 0, *env = e ? e + 0xFE00 : 0;
        int okay = e && DosGetInfoBlocks(&tib, &pib) == NO_ERROR && DosQueryModuleName(pib->pib_hmte, sizeof path, path) == NO_ERROR
                   && strlen(path) < 0x200;
        if (okay) {
            size_t len = strlen(path);
            memcpy(block, path, len + 1);
            memcpy(block + len + 1, "listed second-string", 21);
            block[len + 22] = 0;
            memcpy(env, "WE_OTHER=first\0WE_LISTED=second\0", 33);
            env[33] = 0;
        }
        check("DosExecPgm takes its arguments and environment past 4 GB", okay
              && DosExecPgm(fail, sizeof fail, EXEC_SYNC, block, env, &res, path) == NO_ERROR && res.codeResult == 7);
    }
    /* Native calls (ADR-0213): DosWrite and DosRead with their buffers
     * below 4 GB and their counts past it. */
    {
        PULONG pcount = e ? (PULONG)(e + 0xFF00) : 0;
        char small[8] = { 0 };
        ULONG pos = 0;
        if (e) *pcount = 0;
        check("DosWrite and DosRead with their counts past 4 GB", e
              && DosOpen("C:\\WECOUNT.TXT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                         OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR
              && DosWrite(hf, "count", 5, pcount) == NO_ERROR && *pcount == 5
              && DosSetFilePtr(hf, 0, FILE_BEGIN, &pos) == NO_ERROR && (*pcount = 0, DosRead(hf, small, 5, pcount)) == NO_ERROR
              && *pcount == 5 && memcmp(small, "count", 5) == 0
              && DosClose(hf) == NO_ERROR && DosDelete("C:\\WECOUNT.TXT") == NO_ERROR);
    }
    /* ADR-0213 stage 2: DOSCALLS' calls whose buffers were refused past
     * 4 GB, native now, every pointer there. */
    {
        char *spec = e ? e + 0x20000 : 0, *name = e ? e + 0x20100 : 0, *path = e ? e + 0x20400 : 0;
        PHDIR phdir = e ? (PHDIR)(e + 0x20800) : 0;
        PULONG pcount = e ? (PULONG)(e + 0x20804) : 0, pcb = e ? (PULONG)(e + 0x20808) : 0;
        PFILEFINDBUF3 found = e ? (PFILEFINDBUF3)(e + 0x21000) : 0;
        int okay = e && DosOpen("C:\\WEFIND1.TXT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                                OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR && DosClose(hf) == NO_ERROR
                   && DosOpen("C:\\WEFIND2.TXT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                              OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR && DosClose(hf) == NO_ERROR;
        char first[16] = { 0 };
        if (okay) { memcpy(spec, "C:\\WEFIND?.TXT", 15); *phdir = HDIR_CREATE; *pcount = 1; }
        check("DosFindFirst with its name, handle, buffer and count past 4 GB", okay
              && DosFindFirst(spec, phdir, FILE_NORMAL, found, sizeof(FILEFINDBUF3), pcount, FIL_STANDARD) == NO_ERROR
              && *pcount == 1 && found->cchName == 11 && memcmp(found->achName, "WEFIND", 6) == 0 && *phdir != HDIR_CREATE
              && (memcpy(first, found->achName, 12), 1));
        if (okay) { *pcount = 1; memset(found, 0, sizeof(FILEFINDBUF3)); }
        check("and DosFindNext the other file there, then the end", okay
              && DosFindNext(*phdir, found, sizeof(FILEFINDBUF3), pcount) == NO_ERROR && *pcount == 1
              && found->cchName == 11 && memcmp(found->achName, "WEFIND", 6) == 0 && !same(found->achName, first)
              && (*pcount = 1, DosFindNext(*phdir, found, sizeof(FILEFINDBUF3), pcount)) == ERROR_NO_MORE_FILES
              && DosFindClose(*phdir) == NO_ERROR);
        if (e) { DosDelete("C:\\WEFIND1.TXT"); DosDelete("C:\\WEFIND2.TXT"); }
        PTIB tib;
        PPIB pib;
        char low[CCHMAXPATH];
        check("DosQueryModuleName writes its name past 4 GB", e && DosGetInfoBlocks(&tib, &pib) == NO_ERROR
              && DosQueryModuleName(pib->pib_hmte, sizeof low, low) == NO_ERROR
              && DosQueryModuleName(pib->pib_hmte, 256, name) == NO_ERROR && same(name, low) && low[0]);
        check("DosQueryExtLIBPATH writes its path past 4 GB", e && DosSetExtLIBPATH("C:\\WEPATH", BEGIN_LIBPATH) == NO_ERROR
              && DosQueryExtLIBPATH(path, BEGIN_LIBPATH) == NO_ERROR && same(path, "C:\\WEPATH")
              && DosSetExtLIBPATH("", BEGIN_LIBPATH) == NO_ERROR);
        if (e) { memcpy(spec, "C:", 3); *pcb = 0x200; }
        if (e) memset(found, 0xFF, 64);
        check("DosQueryFSAttach with its name, buffer and length past 4 GB", e
              && DosQueryFSAttach(spec, 0, FSAIL_QUERYNAME, (PVOID)found, pcb) == NO_ERROR && *pcb > 10 && *pcb <= 0x200
              && *(USHORT *)found == 3 && same((char *)found + 8, "C:"));
    }
    {
        HPIPE hc = 0;
        TID tid = 0;
        char *out = e ? e + 0x22000 : 0, *in = e ? e + 0x22100 : 0;
        PULONG pcb = e ? (PULONG)(e + 0x22200) : 0, pstate = e ? (PULONG)(e + 0x22204) : 0;
        PAVAILDATA avail = e ? (PAVAILDATA)(e + 0x22208) : 0;
        int okay = e && DosCreateNPipe("\\PIPE\\WEHIGH", &pipe_server, NP_ACCESS_DUPLEX,
                                       NP_NOWAIT | NP_TYPE_MESSAGE | NP_READMODE_MESSAGE | 1, 512, 512, 0) == NO_ERROR
                   && DosConnectNPipe(pipe_server) == ERROR_PIPE_NOT_CONNECTED
                   && DosOpen("\\PIPE\\WEHIGH", &hc, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
                              OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR;
        while (okay && DosConnectNPipe(pipe_server) == ERROR_PIPE_NOT_CONNECTED) DosSleep(1);
        /* Both ends block from here: the server's thread waits for the
         * question rather than finding none yet. */
        okay = okay && DosSetNPHState(hc, NP_READMODE_MESSAGE) == NO_ERROR
               && DosSetNPHState(pipe_server, NP_READMODE_MESSAGE) == NO_ERROR;
        /* The server peeks at a message past 4 GB before its thread reads it. */
        if (okay) { memcpy(out, "ask", 3); memset(in, 0, 16); *pcb = 0; }
        ULONG n = 0;
        okay = okay && DosWrite(hc, "peek", 4, &n) == NO_ERROR;
        check("DosPeekNPipe writes its buffer, count, data and state past 4 GB", okay
              && DosPeekNPipe(pipe_server, in, 16, pcb, avail, pstate) == NO_ERROR && *pcb == 4 && memcmp(in, "peek", 4) == 0
              && avail->cbmessage == 4 && *pstate == NP_STATE_CONNECTED);
        char drain[8];
        okay = okay && DosRead(pipe_server, drain, sizeof drain, &n) == NO_ERROR
               && DosCreateThread(&tid, pipe_reply, 0, 0, 65536) == NO_ERROR;
        if (okay) { memset(in, 0, 16); *pcb = 0; }
        check("DosTransactNPipe sends and receives past 4 GB", okay
              && DosTransactNPipe(hc, out, 3, in, 16, pcb) == NO_ERROR && *pcb == 5 && memcmp(in, "reply", 5) == 0);
        if (tid) DosWaitThread(&tid, DCWW_WAIT);
        if (hc) DosClose(hc);
        if (pipe_server) DosClose(pipe_server);
        /* DosCallNPipe: its name, question, answer and count past 4 GB. */
        char *name = e ? e + 0x22300 : 0, *q = e ? e + 0x22400 : 0, *answer = e ? e + 0x22500 : 0;
        tid = 0;
        okay = e && DosCreateNPipe("\\PIPE\\WECALL", &call_server, NP_ACCESS_DUPLEX,
                                   NP_TYPE_MESSAGE | NP_READMODE_MESSAGE | 1, 512, 512, 0) == NO_ERROR
               && DosCreateThread(&tid, call_reply, 0, 0, 65536) == NO_ERROR;
        if (okay) { memcpy(name, "\\PIPE\\WECALL", 13); q[0] = 'q'; memset(answer, 0, 16); *pcb = 0; }
        check("DosCallNPipe with its name, question, answer and count past 4 GB", okay
              && DosCallNPipe(name, q, 1, answer, 16, pcb, 5000) == NO_ERROR && *pcb == 6 && memcmp(answer, "answer", 6) == 0);
        if (tid) DosWaitThread(&tid, DCWW_WAIT);
        if (call_server) DosClose(call_server);
    }
    /* ADR-0213 stage 3b (round twenty): the rest of DOSCALLS, queues and
     * conversions with their memory past 4 GB. */
    {
        char *pool = e ? e + 0x24000 : 0;
        PVOID *pblock = e ? (PVOID *)(e + 0x23000) : 0;
        PHQUEUE phq = e ? (PHQUEUE)(e + 0x23010) : 0;
        PREQUESTDATA request = e ? (PREQUESTDATA)(e + 0x23020) : 0;
        PULONG pcb = e ? (PULONG)(e + 0x23030) : 0;
        PVOID *pdata = e ? (PVOID *)(e + 0x23038) : 0;
        PBYTE priority = e ? (PBYTE)(e + 0x23040) : 0;
        char *element = e ? e + 0x23100 : 0, *text = e ? e + 0x23200 : 0, *name = e ? e + 0x23400 : 0;
        PVOID first = NULL;
        HEV arrived = 0;
        check("a pool past 4 GB gives blocks there, and takes them back", e
              && DosSubSetMem(pool, DOSSUB_INIT, 4096) == NO_ERROR
              && DosSubAllocMem(pool, pblock, 100) == NO_ERROR && (first = *pblock) == (PVOID)(pool + 64)
              && (memset(first, 0x5A, 100), 1)
              && DosSubAllocMem(pool, pblock, 100) == NO_ERROR && *pblock == (PVOID)(pool + 64 + 104)
              && DosSubFreeMem(pool, first, 100) == NO_ERROR
              && DosSubAllocMem(pool, pblock, 4000) == ERROR_DOSSUB_NOMEM
              && DosSubSetMem(pool + 2048, DOSSUB_INIT, 1024) == ERROR_DOSSUB_OVERLAP
              && DosSubUnsetMem(pool) == NO_ERROR && DosSubAllocMem(pool, pblock, 8) != NO_ERROR);
        if (e) { memcpy(name, "\\QUEUES\\WEHIGH.QUE", 19); memcpy(element, "element", 8); *pdata = NULL; *pcb = 0; }
        DosCreateEventSem(NULL, &arrived, 0, FALSE);
        check("a queue's element past 4 GB comes back at its address", e
              && DosCreateQueue(phq, QUE_FIFO, name) == NO_ERROR
              && DosWriteQueue(*phq, 7, 8, element, 0) == NO_ERROR
              && DosReadQueue(*phq, request, pcb, pdata, 0, DCWW_NOWAIT, priority, arrived) == NO_ERROR
              && *pdata == (PVOID)element && *pcb == 8 && request->ulData == 7
              && DosCloseQueue(*phq) == NO_ERROR);
        DosCloseEventSem(arrived);
        if (e) memcpy(text, "lower case", 11);
        check("DosMapCase maps a string past 4 GB where it is", e
              && DosMapCase(10, NULL, text) == NO_ERROR && same(text, "LOWER CASE"));
        if (e) memcpy(name, "WENOMOD", 8);
        check("DosLoadModule names the module it did not find past 4 GB", e
              && DosLoadModule(text, 64, name, (PHMODULE)pcb) != NO_ERROR && same(text, "WENOMOD"));
    }
    /* The reservation area (ADR-0210 stage 5): 32 GB reserved in eight
     * blocks, ten times the frames, a page of each committed and touched;
     * a commit past the frames fails at its call. */
    PVOID area[8];
    int a, reserved = 1, touched = 1;
    for (a = 0; a < 8; a++) {
        area[a] = 0;
        reserved &= DosAllocMem(&area[a], 0xFFFF0000UL, PAG_READ | PAG_WRITE | WRP_OBJ_AREA) == NO_ERROR
                    && (ULONG_PTR)area[a] >= 0x8000000000UL;
    }
    check("32 GB reserved past 4 GB", reserved);
    for (a = 0; a < 8 && reserved; a++) {
        char *page = (char *)area[a] + 0x80000000UL;
        touched &= DosSetMem(page, 0x1000, PAG_COMMIT | PAG_READ | PAG_WRITE) == NO_ERROR;
        if (touched) { page[0] = (char)('0' + a); page[0xFFF] = (char)('0' + a); }
        touched &= touched && page[0] == (char)('0' + a) && page[0xFFF] == (char)('0' + a);
    }
    check("a page of each committed and touched", reserved && touched);
    PVOID over = 0;
    check("committing past the frames fails at the call",
          DosAllocMem(&over, 0xC0000000UL, PAG_COMMIT | PAG_READ | PAG_WRITE | WRP_OBJ_AREA) == ERROR_NOT_ENOUGH_MEMORY);
    check("WRP_OBJ_AREA with OBJ_TILE is refused",
          DosAllocMem(&over, 0x1000, PAG_READ | PAG_WRITE | WRP_OBJ_AREA | OBJ_TILE) == ERROR_INVALID_PARAMETER);
    for (a = 0; a < 8; a++) if (area[a]) DosFreeMem(area[a]);
    check("DosFreeMem past 4 GB", e && DosFreeMem(ext) == NO_ERROR && DosFreeMem(ext) == ERROR_INVALID_ADDRESS);
    check("DosFreeMem of the 2.25 GB", big && DosFreeMem(big) == NO_ERROR);
    return 0;
}

/* Run with "deep" (we_deep.exe, linked with --stack 1M --stack-commit 64K;
 * ADR-0180 addendum part 14): the TIB gives a 1 MB stack, the top 64 KB
 * committed at the start, and 256 KB of recursion grows into the rest. */
static int run_deep(void)
{
    PTIB tib = 0;
    PPIB pib = 0;
    ULONG cb = 4096, flags = 0;
    DosGetInfoBlocks(&tib, &pib);
    char *bottom = (char *)tib->tib_pstack, *top = (char *)tib->tib_pstacklimit;
    check("the stack is 1 MB", top - bottom == 1024 * 1024);
    check("its top 64 KB committed at the start",
          DosQueryMem(top - 60 * 1024, &cb, &flags) == NO_ERROR && (flags & PAG_COMMIT) && !(flags & PAG_GUARD));
    cb = 4096;
    check("below them a reserved page", DosQueryMem(bottom + 64 * 1024, &cb, &flags) == NO_ERROR && !(flags & PAG_COMMIT));
    check("256 KB of recursion", deep(64) == 0);
    return 0;
}

/* Run with "area": how many blocks of nearly 4 GB the reservation area
 * past 4 GB holds, its size being the host's setting (ADR-0210). */
static int run_area(void)
{
    PVOID p;
    int n = 0;
    while (n < 200 && DosAllocMem(&p, 0xFFFF0000UL, PAG_READ | PAG_WRITE | WRP_OBJ_AREA) == NO_ERROR
           && (ULONG_PTR)p >= 0x8000000000UL) n++;
    printf("the area holds %d blocks of 4 GB\n", n);
    return 0;
}

int main(int argc, char **argv)
{
    if (argc >= 2 && same(argv[1], "deep")) return run_deep();
    if (argc >= 2 && same(argv[1], "high")) return run_high();
    if (argc >= 2 && same(argv[1], "area")) return run_area();
    if (argc >= 2 && same(argv[1], "child")) return run_child();
    if (argc >= 2 && same(argv[1], "listed")) return run_listed(argc, argv);
    if (argc >= 2 && same(argv[1], "startapp")) return run_startapp();
    out("Hello from WE, Warpine's 64-bit platform!\r\n");
    check("ULONG is 32-bit", sizeof(ULONG) == 4);
    check("pointers and ULONG_PTR are 64-bit", sizeof(PVOID) == 8 && sizeof(ULONG_PTR) == 8);
    check("calls through a table of pointers", table[0](21) == 42 && table[1](5) == 15);
    check("pointers in data", same(words[2], "two"));
    volatile unsigned long long big = 0x123456789ULL;
    check("64-bit arithmetic", big * 16 == 0x1234567890ULL && (big >> 32) == 1);
    check("the program's name is argv[0]", argc >= 1 && argv[0] && argv[0][0]);
    check("its arguments", argc == 3 && same(argv[1], "one") && same(argv[2], "two"));
    check("a file written, read back and deleted", file_round_trip());
    ULONG version = 0;
    check("DosQuerySysInfo", DosQuerySysInfo(QSV_VERSION_MAJOR, QSV_VERSION_MAJOR, &version, sizeof version) == NO_ERROR
                             && version == 20);
    DATETIME dt;
    check("DosGetDateTime", DosGetDateTime(&dt) == NO_ERROR && dt.year >= 2000 && dt.month >= 1 && dt.month <= 12);
    check("DosSleep", DosSleep(1) == NO_ERROR);
    PTIB tib = 0;
    PPIB pib = 0;
    int local = 0;
    check("DosGetInfoBlocks", DosGetInfoBlocks(&tib, &pib) == NO_ERROR && tib && pib
          && tib->tib_ptib2 && tib->tib_ptib2->tib2_ultid == 1 && pib->pib_ulpid != 0
          && pib->pib_pchcmd && same(pib->pib_pchcmd, argv[0])
          && (char *)tib->tib_pstack <= (char *)&local && (char *)&local < (char *)tib->tib_pstacklimit);
    PVOID mem = (PVOID)~0UL;      /* both halves set: Warpine clears the upper one */
    int allocated = DosAllocMem(&mem, 4096, PAG_READ | PAG_WRITE | PAG_COMMIT) == NO_ERROR;
    check("DosAllocMem fills an 8-byte place", allocated && (ULONG_PTR)mem < 0x100000000UL && (ULONG_PTR)mem != 0
          && ((*(volatile ULONG *)mem = 0xFEEDu) == 0xFEEDu) && DosFreeMem(mem) == NO_ERROR);
    char buf[64];
    int n = snprintf(buf, sizeof buf, "%d %s %lx %p", 42, "we", 0x123456789UL, (void *)0x10000);
    /* The runtime prints %p in eight digits: WE's addresses lie below 4 GB. */
    check("snprintf with 64-bit values", n > 0 && same(buf, "42 we 123456789 0x00010000"));
    /* Doubles through the System V va_list (in XMM registers), as %a
     * shows them exactly (round seven D1). */
    n = snprintf(buf, sizeof buf, "%a %.1A %a %.3e", 0.1, 1.0 / 3.0, 5e-324, 1234.5);
    check("snprintf %a / %A and %e of doubles", n > 0 && same(buf, "0x1.999999999999ap-4 0X1.5P-2 0x0.0000000000001p-1022 1.234e+03"));
    char *heap = malloc(100000);
    char *small = malloc(24);
    int heaped = heap && small && ((ULONG_PTR)heap & 15) == 0 && ((ULONG_PTR)small & 15) == 0;
    if (heaped) { memset(heap, 'x', 100000); strcpy(small, "on the heap"); heaped = heap[99999] == 'x' && same(small, "on the heap"); }
    free(heap);
    free(small);
    check("malloc and free, 16-byte aligned", heaped);
    TID tid = 0;
    APIRET trc = DosCreateThread(&tid, worker, 21, 0, 65536);
    if (trc == NO_ERROR) trc = DosWaitThread(&tid, DCWW_WAIT);
    check("DosCreateThread runs a WE thread", trc == NO_ERROR && tid > 1 && thread_result == 42 && thread_id == tid);
    check("DosExitList adds an exit routine", DosExitList(EXLST_ADD, at_exit) == NO_ERROR);
    volatile int jumped = 0;
    int got = setjmp(jump_buf);
    if (got == 0) {
        jumped = 1;
        jump_back();
    }
    check("setjmp and longjmp", got == 42 && jumped == 1);
    PCHAR table[2] = { "one", "two" };
    char msg[80];
    ULONG cb = 0;
    check("DosInsertMessage with a table of strings",
          DosInsertMessage(table, 2, "%1 and %2", 9, msg, sizeof msg, &cb) == NO_ERROR && cb == 11 && !memcmp(msg, "one and two", 11));
    cb = 0;
    APIRET mrc = DosGetMessage(table, 2, msg, sizeof msg - 1, 1, "WE_HELLO.MSG", &cb);
    if (cb < sizeof msg) msg[cb] = 0;
    check("DosGetMessage from the bound message file", mrc == NO_ERROR && same(msg, "WEH0001: one meets two.\r\n"));
    /* 32 KB on the stack: its pages are committed as they are touched, the
       guard page moving down (ADR-0114, for WE programs too). */
    volatile char deep[32 * 1024];
    for (unsigned i = 0; i < sizeof deep; i += 512) deep[i] = (char)i;
    check("the stack grows", deep[sizeof deep - 512] == (char)(sizeof deep - 512));
    /* <math.h> on the x87 in long mode too; long is 64-bit here. */
    volatile double two = 2.0, past_32_bits = 6000000000.5;
    check("float and long double math", sqrtf((float)two) == 1.41421356f && fabsl(powl(two, 0.5L) - 1.41421356237309504880L) < 1e-18L
          && cbrtl(-27.0L) == -3.0L && copysign(3.0, -0.0) == -3.0);
    check("lround returns a 64-bit long", lround(past_32_bits) == 6000000001L && sizeof(long) == 8);
    char conv[32];
    snprintf(conv, sizeof conv, "%" PRId64, (int64_t)-1234567890123);
    /* SSE does WE's double arithmetic: fesetround reaches its MXCSR. */
    /* 1/10's nearest double lies above it, so rounding downward gives a
       smaller one; each result stored at once, as the compilers do not
       keep arithmetic on their side of fesetround. */
    volatile double one = 1.0, ten = 10.0, fa = 1 + 0x1p-30, fb = 1 - 0x1p-30;
    fesetround(FE_DOWNWARD);
    volatile double tenth_down = one / ten;
    fesetround(FE_TONEAREST);
    volatile double tenth_near = one / ten;
    check("fesetround reaches SSE; fma rounded once", tenth_down < tenth_near && fegetround() == FE_TONEAREST
          && fma(fa, fb, -1.0) == -0x1p-60);
    check("strtold and PRId64 (long is 64-bit)", strtold("0.1", NULL) == 0.1L && strtof("0.5", NULL) == 0.5f
          && same(conv, "-1234567890123"));
    printf("we_hello: printf works too (%d arguments)\n", argc);
    check("DosWrite wrote every byte", written_total > 0);
    out("we_hello: done\r\n");
    return 7;
}
