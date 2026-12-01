/* ne_dll_test.c — 16-bit DLLs of the program's own (OS/2 1.x NE DLLs):
 * NEDLL16 imported at load time, NEDYN16 loaded with DosLoadModule;
 * their initialization, data, exports by ordinal and by name, and a DLL
 * calling DOSCALLS. Open Watcom's 16-bit C runtime, small model. */
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

int far pascal DllInitialized(void);
int far pascal DllAdd(int a, int b);
int far pascal DllNext(void);
void far pascal DllGreeting(char far *buf, int cb);
unsigned far pascal DllPid(void);

typedef int (far pascal *PFN0)(void);
typedef int (far pascal *PFN1)(int);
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
    PIDINFO pi;
    USHORT rc;

    /* NEDLL16, imported: loaded and initialized before main. */
    check("imported DLL initialized", DllInitialized() == 1);
    check("DllAdd(2, 3) = 5", DllAdd(2, 3) == 5);
    check("DLL data: DllNext() = 101", DllNext() == 101);
    check("DLL data kept: DllNext() = 102", DllNext() == 102);
    DllGreeting(buf, sizeof buf);
    check("DLL string data", strcmp(buf, "hello from NEDLL16") == 0);
    DosGetPID(&pi);
    check("DLL calls DOSCALLS (DosGetPID)", DllPid() == pi.pid);

    /* The imported DLL by handle. */
    rc = DosGetModHandle("NEDLL16", &h);
    check("DosGetModHandle(NEDLL16)", rc == 0 && h != 0);
    rc = DosGetModName(h, sizeof buf, buf);
    check("DosGetModName ends NEDLL16.DLL", rc == 0 && strlen(buf) >= 11
        && stricmp(buf + strlen(buf) - 11, "NEDLL16.DLL") == 0);
    rc = DosLoadModule(fail, sizeof fail, "NEDLL16", &h2);
    check("DosLoadModule(NEDLL16) = same handle", rc == 0 && h2 == h);
    rc = DosGetProcAddr(h, "DLLADD", &f);
    check("DosGetProcAddr by name", rc == 0 && ((PFN2)f)(20, 22) == 42);
    rc = DosGetProcAddr(h, (PSZ)MAKEP(0, 3), &f);
    check("DosGetProcAddr by ordinal shares data", rc == 0 && ((PFN0)f)() == 103);
    rc = DosGetProcAddr(h, "#3", &f);
    check("DosGetProcAddr by \"#3\"", rc == 0 && ((PFN0)f)() == 104);
    rc = DosGetProcAddr(h, "NOSUCHPROC", &f);
    check("unknown name: ERROR_PROC_NOT_FOUND", rc == 127);
    check("DosFreeModule (load count)", DosFreeModule(h2) == 0);
    check("still loaded: DllNext() = 105", DllNext() == 105);

    /* NEDYN16, loaded at run time: its initialization runs in the call. */
    rc = DosLoadModule(fail, sizeof fail, "NEDYN16", &hdyn);
    check("DosLoadModule(NEDYN16)", rc == 0 && hdyn != 0 && hdyn != h);
    rc = DosGetProcAddr(hdyn, "DYNINITIALIZED", &f);
    check("loaded DLL initialized (DS its data)", rc == 0 && ((PFN0)f)() == 7);
    rc = DosGetProcAddr(hdyn, "DYNHANDLE", &f);
    check("initialization got its handle in DI", rc == 0 && (HMODULE)((PFN0)f)() == hdyn);
    rc = DosGetProcAddr(hdyn, (PSZ)MAKEP(0, 2), &f);
    check("DynTwice(21) = 42", rc == 0 && ((PFN1)f)(21) == 42);
    check("DosFreeModule(NEDYN16)", DosFreeModule(hdyn) == 0);
    rc = DosGetModHandle("NEDYN16", &h2);
    check("freed: DosGetModHandle fails", rc != 0);

    /* A DLL that is not there. */
    fail[0] = 0;
    rc = DosLoadModule(fail, sizeof fail, "NOSUCH16", &h2);
    check("missing DLL: ERROR_FILE_NOT_FOUND", rc == 2);
    check("failure buffer names it", stricmp(fail, "NOSUCH16") == 0);

    printf("ne_dll_test: done %d/%d\n", checks - failures, checks);
    return failures;
}
