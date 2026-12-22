/* SPDX-License-Identifier: GPL-3.0-or-later */
/* samples/we_dll_test - WE programs and WE DLLs (ADR-0198), built by GCC
 * or clang (Open Watcom builds no 64-bit code). It prints an ok or FAIL
 * line for each check:
 *   - load-time imports: calls into WE_DLL.DLL, linked with it as an input
 *     of `lx-link --we`; a string pointer from its data (an 8-byte fixup);
 *   - its initialization ran once, before the program, after that of
 *     WE_DEP.DLL, which it imports, and a call through to WE_DEP;
 *   - DosLoadModule of WE_DYN.DLL, DosQueryProcAddr by name and by
 *     ordinal, calls through the entry points; its _DLL_InitTerm got its
 *     module handle; an entry point it does not have; DosFreeModule, whose
 *     termination call prints a line of its own;
 *   - WinLoadLibrary of WE_DYN.DLL again, WinLoadProcedure, a call
 *     through it, its _DLL_InitTerm's handle as the HLIB, WinDeleteLibrary
 *     (round seven W4);
 *   - SOMLoadModule of WE_SOM.DLL, a class library: its SOMInitModule
 *     with the version and class name, while another thread's
 *     DosLoadModule still initializes the DLL (ADR-0219);
 *     SOMDeleteModule;
 *   - DosLoadModule of LX32.DLL, a 32-bit DLL: ERROR_BAD_EXE_FORMAT.
 * we_dll_lx.exe, a 32-bit program, checks the other way round. */
#define INCL_DOS
#define INCL_WIN
#include <os2.h>
#include <os2/pm.h>
#include <som.h>

ULONG APIENTRY WeDllAdd(ULONG a, ULONG b);
ULONG APIENTRY WeDllInits(void);
ULONG APIENTRY WeDllDepFirst(void);
ULONG APIENTRY WeDllSquarePlus(ULONG x);
const char *APIENTRY WeDllGreeting(void);
ULONG APIENTRY WeDepInits(void);

typedef ULONG (APIENTRY *ONE_ARG)(ULONG);
typedef ULONG (APIENTRY *NO_ARG)(void);

static ULONG passed, failed;

static void say(const char *s)
{
    ULONG n = 0, w;
    while (s[n]) n++;
    DosWrite(1, (PVOID)s, n, &w);
}

static void check(const char *what, int ok)
{
    say(ok ? "ok   " : "FAIL ");
    say(what);
    say("\r\n");
    if (ok) passed++; else failed++;
}

static int same(const char *a, const char *b)
{
    while (*a && *a == *b) { a++; b++; }
    return *a == *b;
}

static HMODULE som_other;

static void APIENTRY load_som(ULONG_PTR arg)
{
    (void)arg;
    if (DosLoadModule(0, 0, "WE_SOM", &som_other) != NO_ERROR) som_other = 0;
}

int main(void)
{
    check("a load-time import: WeDllAdd(2, 3) is 5", WeDllAdd(2, 3) == 5);
    check("a string pointer in the DLL's data", same(WeDllGreeting(), "hello from a WE DLL"));
    check("the DLL initialized once, before the program", WeDllInits() == 1);
    check("the DLL it imports initialized before it", WeDllDepFirst() == 1 && WeDepInits() == 1);
    check("a call through to the DLL it imports", WeDllSquarePlus(7) == 50);

    char fail[32];
    HMODULE h = 0;
    APIRET rc = DosLoadModule(fail, sizeof fail, "WE_DYN", &h);
    check("DosLoadModule loads a WE DLL", rc == NO_ERROR && h != 0);
    PFN pfn = 0;
    check("DosQueryProcAddr by name", DosQueryProcAddr(h, 0, "WeDynTriple", &pfn) == NO_ERROR && pfn != 0
          && ((ONE_ARG)(void (*)(void))pfn)(5) == 15);
    PFN by_ordinal = 0;
    check("DosQueryProcAddr by ordinal", DosQueryProcAddr(h, 2, NULL, &by_ordinal) == NO_ERROR && by_ordinal != 0);
    check("its _DLL_InitTerm got its module handle", by_ordinal && ((NO_ARG)(void (*)(void))by_ordinal)() == h);
    PFN inits = 0;
    check("its _DLL_InitTerm ran once", DosQueryProcAddr(h, 0, "WeDynInits", &inits) == NO_ERROR
          && ((NO_ARG)(void (*)(void))inits)() == 1);
    PFN none = (PFN)1;
    check("an entry point it does not have", DosQueryProcAddr(h, 0, "WeDynMissing", &none) == ERROR_PROC_NOT_FOUND);
    check("DosFreeModule", DosFreeModule(h) == NO_ERROR);

    /* PMWIN's module calls (round seven W4): the same DLL through
     * WinLoadLibrary, its procedures through WinLoadProcedure. */
    HLIB hl = WinLoadLibrary(0, "WE_DYN");
    check("WinLoadLibrary loads a WE DLL", hl != 0);
    PFNWP triple = hl ? WinLoadProcedure(0, hl, "WeDynTriple") : 0;
    check("WinLoadProcedure, and a call through it", triple && ((ONE_ARG)(void (*)(void))triple)(4) == 12);
    PFNWP mod = hl ? WinLoadProcedure(0, hl, "WeDynModule") : 0;
    check("its _DLL_InitTerm got the HLIB", mod && ((NO_ARG)(void (*)(void))mod)() == hl);
    check("WinLoadProcedure of an entry point it does not have", hl && WinLoadProcedure(0, hl, "WeDynMissing") == 0);
    check("WinDeleteLibrary", hl && WinDeleteLibrary(0, hl));

    /* SOM's class library load path: SOMLoadModule finds WE_SOM.DLL and
     * calls its SOMInitModule; SOMDeleteModule frees it. */
    somToken som = 0;
    TID tid = 0;
    DosCreateThread(&tid, load_som, 0, 0, 65536);
    DosSleep(50);
    check("SOMLoadModule loads a WE class library",
          SOMLoadModule("WeSomThing", "WE_SOM", "SOMInitModule", 1, 2, &som) == 0 && som != 0);
    PFN recorded = 0;
    check("its SOMInitModule got the version and the class name",
          som && DosQueryProcAddr((HMODULE)(ULONG_PTR)som, 0, "WeSomRecorded", &recorded) == NO_ERROR
          && ((NO_ARG)(void (*)(void))recorded)() == 1);
    DosWaitThread(&tid, DCWW_WAIT);
    check("the other thread's load got it too", som_other && som_other == (HMODULE)(ULONG_PTR)som);
    check("SOMDeleteModule", som && SOMDeleteModule(som) == 0 && DosQueryModuleHandle("WE_SOM", &som_other) == NO_ERROR);
    check("the last free unloads it", DosFreeModule(som_other) == NO_ERROR
          && DosQueryModuleHandle("WE_SOM", &som_other) != NO_ERROR);

    HMODULE lx = 1;
    check("a 32-bit DLL is refused (ERROR_BAD_EXE_FORMAT)",
          DosLoadModule(fail, sizeof fail, "LX32", &lx) == ERROR_BAD_EXE_FORMAT && lx == 0);

    say(failed ? "we_dll_test: failed\r\n" : "we_dll_test: done\r\n");
    return failed ? 1 : 0;
}
