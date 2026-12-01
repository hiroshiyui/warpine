/* nedll16.c — a 16-bit OS/2 1.x DLL of the program's own (ne_dll_test),
 * imported by the program: far Pascal routines on Open Watcom's 16-bit
 * DLL startup, data in the DLL's own segment, a call into DOSCALLS. */
#define INCL_DOS
#include <os2.h>
#include <stdlib.h>

static int counter = 100;
static char greeting[] = "hello from NEDLL16";

/* Open Watcom's 16-bit DLL startup (its initialization routine) set the
 * DLL's C runtime up: the OS version is known. */
int far pascal _loadds DllInitialized(void) { return _osmajor != 0; }

int far pascal _loadds DllAdd(int a, int b) { return a + b; }

int far pascal _loadds DllNext(void) { return ++counter; }

void far pascal _loadds DllGreeting(char far *buf, int cb)
{
    int i;
    for (i = 0; i < cb - 1 && greeting[i]; i++) buf[i] = greeting[i];
    buf[i] = 0;
}

/* A call from the DLL into a built-in module. */
unsigned far pascal _loadds DllPid(void)
{
    PIDINFO pi;
    return DosGetPID(&pi) == 0 ? pi.pid : 0;
}
