/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * clock_shim.c - a host clock a test can move (LD_PRELOAD)
 *
 * CLOCK_REALTIME, as warpine's own code asks for it through the C library,
 * is the host's plus the seconds in the 8-byte file $CLOCK_SHIM names, read
 * at each call; every other clock is the host's. So the wall clock jumps
 * for one process tree only, as when an administrator sets it or the
 * machine has slept.
 */
#define _GNU_SOURCE
#include <fcntl.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

static const volatile long long *moved;

/* Mapped before the process confines itself. */
__attribute__((constructor)) static void open_shim(void)
{
    const char *name = getenv("CLOCK_SHIM");
    int fd = name ? open(name, O_RDONLY | O_CLOEXEC) : -1;
    if (fd < 0) return;
    void *p = mmap(0, sizeof *moved, PROT_READ, MAP_SHARED, fd, 0);
    if (p != MAP_FAILED) moved = p;
    close(fd);
}

int clock_gettime(clockid_t id, struct timespec *ts)
{
    int rc = (int)syscall(SYS_clock_gettime, id, ts);
    if (rc == 0 && moved && id == CLOCK_REALTIME) ts->tv_sec += *moved;
    return rc;
}
