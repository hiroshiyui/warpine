/* ne_lx_test.c — a 16-bit program calling a 32-bit DLL (ADR-0138):
 * NE32DLL, imported, and NE32DYN, loaded with DosLoadModule, both
 * ne32dll.asm — 16-bit entry points in a 16-bit object of a 32-bit (LX)
 * DLL that switch to 32-bit code and back. Their 32-bit initialization
 * runs before the program starts or before DosLoadModule returns; their
 * 32-bit code calls a 32-bit API. Open Watcom's 16-bit C runtime, small
 * model. */
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

int far pascal ADD32(int a, int b);
int far pascal GREET32(char far *buf);
int far pascal SYSVER32(void);
int far pascal INITED32(void);

typedef int (far pascal *PFN0)(void);
typedef int (far pascal *PFN2)(int, int);

static int failures = 0, checks = 0;

static void check(const char *what, int ok)
{
    printf("%s %s\n", ok ? "ok" : "FAIL", what);
    checks++;
    if (!ok) failures++;
}

int main(void)
{
    char buf[64];
    char fail[32];
    HMODULE h, h2, hdyn;
    PFN f;
    USHORT rc;

    check("the 32-bit DLL initialized before main", INITED32() == 1);
    check("ADD32(40, 2) = 42 in 32-bit code", ADD32(40, 2) == 42);
    check("ADD32(-5, 3) = -2", ADD32(-5, 3) == -2);
    memset(buf, 0, sizeof buf);
    check("GREET32: 32-bit code writes a 16:16 buffer", GREET32(buf) == 17 && strcmp(buf, "hello from 32-bit") == 0);
    check("the 32-bit code calls DosQuerySysInfo", SYSVER32() == 20);

    rc = DosGetModHandle("NE32DLL", &h);
    check("DosGetModHandle(NE32DLL)", rc == 0 && h != 0);
    rc = DosGetModName(h, sizeof buf, buf);
    check("DosGetModName ends NE32DLL.DLL", rc == 0 && strlen(buf) >= 11
        && stricmp(buf + strlen(buf) - 11, "NE32DLL.DLL") == 0);
    rc = DosLoadModule(fail, sizeof fail, "NE32DLL", &h2);
    check("DosLoadModule(NE32DLL) = same handle", rc == 0 && h2 == h);
    rc = DosGetProcAddr(h, "ADD32", &f);
    check("DosGetProcAddr by name", rc == 0 && ((PFN2)f)(20, 22) == 42);
    rc = DosGetProcAddr(h, (PSZ)MAKEP(0, 3), &f);
    check("DosGetProcAddr by ordinal (SYSVER32)", rc == 0 && ((PFN0)f)() == 20);
    check("DosFreeModule (load count)", DosFreeModule(h2) == 0);

    rc = DosLoadModule(fail, sizeof fail, "NE32DYN", &hdyn);
    check("DosLoadModule(NE32DYN)", rc == 0 && hdyn != 0 && hdyn != h);
    rc = DosGetProcAddr(hdyn, "INITED32", &f);
    check("its 32-bit initialization ran in the call", rc == 0 && ((PFN0)f)() == 1);
    rc = DosGetProcAddr(hdyn, "ADD32", &f);
    check("NE32DYN's ADD32", rc == 0 && ((PFN2)f)(1, 2) == 3);
    check("DosFreeModule(NE32DYN)", DosFreeModule(hdyn) == 0);
    check("freed: DosGetModHandle fails", DosGetModHandle("NE32DYN", &h2) != 0);

    printf("ne_lx_test: done %d/%d\n", checks - failures, checks);
    return failures;
}
