/* SPDX-License-Identifier: GPL-3.0-or-later */
/* samples/we_tls_test/we_smash.c - a function with the stack protector
 * (-fstack-protector-all), which its caller may make write too far. */
#include "we_tls.h"

int smash(const char *from, unsigned n)
{
    volatile char buffer[16];
    for (unsigned i = 0; i < n; i++) buffer[i] = from[i];
    return buffer[0];
}
