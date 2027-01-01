/* SPDX-License-Identifier: GPL-3.0-or-later */
/* samples/we_tls_test/we_other.c - variables another file uses: the
 * compiler reaches them through the linker's table of distances. */
#include "we_tls.h"

_Thread_local unsigned long other_value = OTHER_FIRST;
_Thread_local unsigned char other_zeros[100];
