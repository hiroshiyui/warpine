/* SPDX-License-Identifier: GPL-3.0-or-later */
/* samples/we_tls_test/we_tls.h - what its files share. */
#ifndef WE_TLS_H
#define WE_TLS_H

/* Two thread-local variables of we_other.c: one with a first value, one
 * without. */
extern _Thread_local unsigned long other_value;
extern _Thread_local unsigned char other_zeros[100];
#define OTHER_FIRST 0x1122334455667788ul

/* we_smash.c: writes `n` bytes into a buffer of 16 on the stack. */
int smash(const char *from, unsigned n);

#endif
