/* SPDX-License-Identifier: GPL-3.0-or-later */
/* recovery.h - the desktop's archives at WPSHELL /DESKTOP's start (round
 * eight S7, recovery.c). */
#ifndef WPSHELL_RECOVERY_H
#define WPSHELL_RECOVERY_H

/* The recovery choices, if the Archive page asks for them and an archive
 * is kept (an archive chosen is put back), then a new archive, if it asks
 * for one; before anything reads the profiles. The result describes what
 * was done. */
const char *recovery_start( HAB hab );

#endif
