/* SPDX-License-Identifier: GPL-3.0-or-later */
/* search_test.c - file searches, directory removal and locked ranges
   (code review 2026-12-04). DosFindFirst / DosFindNext asked for more
   entries than fit the buffer return the rest in later calls (they were
   lost); *phdir is honoured: HDIR_SYSTEM is reused and HDIR_CREATE numbers
   are reused once closed (searches leaked); DosDeleteDir refuses the
   drive's root and the current directory; another handle's locked range
   refuses DosRead / DosWrite with ERROR_LOCK_VIOLATION.
   Writes "search_test: <name>: ok" or "... FAIL got <v> want <v>", then
   "search_test: done <p>/<t>". */
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define DIR_NAME "SRCHTEST"
#define FILES    40

static int passed = 0, total = 0;

static void check(const char *what, ULONG got, ULONG want)
{
    total++;
    if (got == want) { passed++; printf("search_test: %s: ok\n", what); }
    else printf("search_test: %s: FAIL got %lx want %lx\n", what, got, want);
}

static HFILE open_rw(PSZ name, ULONG flags)
{
    HFILE hf = 0;
    ULONG action;
    DosOpen(name, &hf, &action, 0, FILE_NORMAL, flags,
            OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL);
    return hf;
}

/* Entries in the buffer of a search that returned `count` of them. */
static ULONG count_in(char *buf, ULONG count)
{
    FILEFINDBUF3 *f = (FILEFINDBUF3 *)buf;
    ULONG n = 0;
    while (n < count) {
        n++;
        if (f->oNextEntryOffset == 0) break;
        f = (FILEFINDBUF3 *)((char *)f + f->oNextEntryOffset);
    }
    return n;
}

int main(void)
{
    static char buf[512];
    char  name[64];
    HDIR  hdir;
    HFILE a, b;
    ULONG count, seen, i, rc, n, highest;
    FILELOCK lock, none;

    setvbuf(stdout, NULL, _IONBF, 0);
    DosCreateDir((PSZ)DIR_NAME, NULL);
    for (i = 0; i < FILES; i++) {
        sprintf(name, DIR_NAME "\\FILE%04lu.DAT", i);
        DosClose(open_rw((PSZ)name, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS));
    }

    /* 100 asked for, about 15 fit 512 bytes: the rest come later. */
    hdir = HDIR_CREATE;
    count = 100;
    rc = DosFindFirst((PSZ)DIR_NAME "\\*.DAT", &hdir, FILE_NORMAL, buf, sizeof buf, &count, FIL_STANDARD);
    check("first call", rc, NO_ERROR);
    check("first call counts what it wrote", count_in(buf, count), count);
    seen = count;
    while (rc == NO_ERROR) {
        count = 100;
        rc = DosFindNext(hdir, buf, sizeof buf, &count);
        if (rc == NO_ERROR) seen += count;
    }
    check("every entry returned", seen, FILES);
    check("then no more files", rc, ERROR_NO_MORE_FILES);
    check("close", DosFindClose(hdir), NO_ERROR);

    /* HDIR_SYSTEM is the one system handle, reused without closing. */
    rc = NO_ERROR;
    for (i = 0; i < 2000 && rc == NO_ERROR; i++) {
        hdir = HDIR_SYSTEM;
        count = 1;
        rc = DosFindFirst((PSZ)DIR_NAME "\\*.DAT", &hdir, FILE_NORMAL, buf, sizeof buf, &count, FIL_STANDARD);
    }
    check("HDIR_SYSTEM 2000 times", rc, NO_ERROR);
    check("HDIR_SYSTEM handle", hdir, HDIR_SYSTEM);
    check("HDIR_SYSTEM close", DosFindClose(HDIR_SYSTEM), NO_ERROR);

    /* An open search handle passed in is reused. */
    hdir = HDIR_CREATE;
    count = 1;
    DosFindFirst((PSZ)DIR_NAME "\\*.DAT", &hdir, FILE_NORMAL, buf, sizeof buf, &count, FIL_STANDARD);
    n = hdir;
    count = 1;
    rc = DosFindFirst((PSZ)DIR_NAME "\\*.DAT", &hdir, FILE_NORMAL, buf, sizeof buf, &count, FIL_STANDARD);
    check("open handle reused", rc == NO_ERROR && hdir == n, 1);
    DosFindClose(hdir);

    /* Closed numbers come again, so handles stay small. */
    highest = 0;
    for (i = 0; i < 2000; i++) {
        hdir = HDIR_CREATE;
        count = 1;
        if (DosFindFirst((PSZ)DIR_NAME "\\*.DAT", &hdir, FILE_NORMAL, buf, sizeof buf, &count, FIL_STANDARD) != NO_ERROR) break;
        if (hdir > highest) highest = hdir;
        DosFindClose(hdir);
    }
    check("2000 searches opened and closed", i, 2000);
    check("handle numbers reused", highest < 16, 1);

    /* A search that finds nothing leaves no handle open. */
    for (i = 0; i < 1100; i++) {
        hdir = HDIR_CREATE;
        count = 1;
        if (DosFindFirst((PSZ)DIR_NAME "\\*.NONE", &hdir, FILE_NORMAL, buf, sizeof buf, &count, FIL_STANDARD)
            != ERROR_NO_MORE_FILES) break;
    }
    check("1100 empty searches", i, 1100);
    /* A buffer too small for one entry: ERROR_BUFFER_OVERFLOW, no handle kept. */
    for (i = 0; i < 1100; i++) {
        hdir = HDIR_CREATE;
        count = 1;
        if (DosFindFirst((PSZ)DIR_NAME "\\*.DAT", &hdir, FILE_NORMAL, buf, 8, &count, FIL_STANDARD)
            != ERROR_BUFFER_OVERFLOW) break;
    }
    check("1100 searches into a tiny buffer", i, 1100);

    /* Directories that cannot be removed. */
    check("delete the root", DosDeleteDir((PSZ)"\\"), ERROR_ACCESS_DENIED);
    DosCreateDir((PSZ)DIR_NAME "\\SUB", NULL);
    DosSetCurrentDir((PSZ)DIR_NAME "\\SUB");
    check("delete the current directory", DosDeleteDir((PSZ)"\\" DIR_NAME "\\SUB"), ERROR_CURRENT_DIRECTORY);
    DosSetCurrentDir((PSZ)"\\");
    check("delete it from elsewhere", DosDeleteDir((PSZ)DIR_NAME "\\SUB"), NO_ERROR);

    /* Another handle's locked range. */
    a = open_rw((PSZ)DIR_NAME "\\LOCKED.DAT", OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS);
    DosWrite(a, "0123456789", 10, &n);
    b = open_rw((PSZ)DIR_NAME "\\LOCKED.DAT", OPEN_ACTION_OPEN_IF_EXISTS);
    lock.lOffset = 0; lock.lRange = 4;
    none.lOffset = 0; none.lRange = 0;
    check("lock", DosSetFileLocks(a, &none, &lock, 0, 0), NO_ERROR);
    check("read in the range", DosRead(b, name, 2, &n), ERROR_LOCK_VIOLATION);
    check("write in the range", DosWrite(b, "xx", 2, &n), ERROR_LOCK_VIOLATION);
    DosSetFilePtr(b, 6, FILE_BEGIN, &n);
    check("write past the range", DosWrite(b, "xx", 2, &n), NO_ERROR);
    DosSetFilePtr(a, 0, FILE_BEGIN, &n);
    check("the holder reads", DosRead(a, name, 2, &n), NO_ERROR);
    DosClose(a);
    DosClose(b);

    for (i = 0; i < FILES; i++) {
        sprintf(name, DIR_NAME "\\FILE%04lu.DAT", i);
        DosDelete((PSZ)name);
    }
    DosDelete((PSZ)DIR_NAME "\\LOCKED.DAT");
    DosDeleteDir((PSZ)DIR_NAME);

    printf("search_test: done %d/%d\n", passed, total);
    return passed == total ? 0 : 1;
}
