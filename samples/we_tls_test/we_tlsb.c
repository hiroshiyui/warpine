/* SPDX-License-Identifier: GPL-3.0-or-later */
/* samples/we_tls_test/we_tlsb.c - WE_TLSB.DLL: more thread-local variables
 * than a thread has room for, so it cannot be loaded. */
#define INCL_DOS
#include <os2.h>

static _Thread_local char much[0x10000];

char *APIENTRY WeTlsBig(void) { return much; }
