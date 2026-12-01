/* nedyn16.c — a 16-bit DLL of the program's own (ne_dll_test) loaded
 * only at run time, with DosLoadModule, without a C runtime: its own
 * initialization routine records what OS/2 hands it (DI the module
 * handle, DS its data segment). */
#define INCL_DOS
#include <os2.h>

static int initialized = 0;
static unsigned init_hmod = 0;

unsigned get_di(void);
#pragma aux get_di = "mov ax,di" value [ax] modify exact [ax];

/* The DLL's initialization routine (the link's start address): DS is
 * already its data segment. Non-zero: the DLL may load. */
int far pascal DynEntry(void)
{
    init_hmod = get_di();
    initialized = 7;
    return 1;
}

int far pascal _loadds DynInitialized(void) { return initialized; }

unsigned far pascal _loadds DynHandle(void) { return init_hmod; }

int far pascal _loadds DynTwice(int x) { return x * 2; }
