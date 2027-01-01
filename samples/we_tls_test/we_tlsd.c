/* SPDX-License-Identifier: GPL-3.0-or-later */
/* samples/we_tls_test/we_tlsd.c - WE_TLSD.DLL: thread-local variables of a
 * DLL, loaded while the program's threads run. */
#define INCL_DOS
#include <os2.h>

#define FIRST 1000
static _Thread_local ULONG count = FIRST;
static _Thread_local char text[32] = "first";
/* A pointer as a first value: a fixup inside the thread-local block. */
static char text_of_all[] = "all";
static _Thread_local char *place = text_of_all;
static _Alignas(64) _Thread_local char aligned[3];
static ULONG at_init;

int __dll_initialize(void)
{
    at_init = count;
    return 1;
}

/* Count the calling thread's calls, from FIRST. */
ULONG APIENTRY WeTlsCount(void) { return ++count; }

/* The thread's own text, and whether its neighbours are as they should. */
char *APIENTRY WeTlsText(void)
{
    return (ULONG_PTR)aligned % 64 == 0 && aligned[0] == 0 && place == text_of_all ? text : NULL;
}

/* What the count was when the DLL was initialized. */
ULONG APIENTRY WeTlsInit(void) { return at_init; }
