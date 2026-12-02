/* SPDX-License-Identifier: GPL-3.0-or-later */
#define INCL_DOS
#include <os2.h>
#include <stdio.h>
#include <string.h>

/* DosMove's refusals (the Control Program Reference): an existing target
 * (ERROR_ACCESS_DENIED), a directory into itself or below it
 * (ERROR_CIRCULARITY_REQUESTED), the current directory or one above it
 * (ERROR_DIRECTORY_IN_CDS); a case change of the same name is a rename. */
static int passed, total;

static void check(const char *name, ULONG got, ULONG want)
{
    total++;
    if (got == want) { passed++; printf("fs_ops_test: %s: ok\n", name); }
    else printf("fs_ops_test: %s: FAIL got %lu want %lu\n", name, got, want);
}

static void make(const char *name)
{
    HFILE hf;
    ULONG action, written;
    if (DosOpen((PSZ)name, &hf, &action, 0, 0, 0x0012, 0x0012, NULL) == 0) {
        DosWrite(hf, (PVOID)name, strlen(name), &written);
        DosClose(hf);
    }
}

static void move_checks(void)
{
    char         full[CCHMAXPATH], into[CCHMAXPATH], sub[CCHMAXPATH], back[CCHMAXPATH];
    FILEFINDBUF3 ff;
    HDIR         hd = HDIR_CREATE;
    ULONG        n = 1;
    DosCreateDir("mvdir", NULL);
    DosCreateDir("mvdir\\sub", NULL);
    make("mvdir\\a.txt");
    make("mvdir\\b.txt");
    check("DosMove onto an existing file", DosMove("mvdir\\a.txt", "mvdir\\b.txt"), 5);
    check("DosMove changing only the case", DosMove("mvdir\\a.txt", "mvdir\\A.Txt"), 0);
    {
        int found = 0;
        if (DosFindFirst("mvdir\\*.txt", &hd, FILE_NORMAL, &ff, sizeof(ff), &n, FIL_STANDARD) == 0) {
            do { if (strcmp(ff.achName, "A.Txt") == 0) found = 1; n = 1; }
            while (DosFindNext(hd, &ff, sizeof(ff), &n) == 0);
            DosFindClose(hd);
        }
        check("... the directory lists the new spelling", found, 1);
    }
    check("DosMove of a directory below itself", DosMove("mvdir", "mvdir\\sub\\x"), 250);
    DosQueryPathInfo("mvdir", FIL_QUERYFULLNAME, full, sizeof(full));
    DosQueryPathInfo("mvdir\\sub", FIL_QUERYFULLNAME, sub, sizeof(sub));
    DosQueryPathInfo("mvdir2", FIL_QUERYFULLNAME, into, sizeof(into));
    DosQueryPathInfo(".", FIL_QUERYFULLNAME, back, sizeof(back));
    DosSetCurrentDir(sub);
    check("DosMove of the directory above the current one", DosMove(full, into), 251);
    DosSetCurrentDir(back);
    check("... allowed again from elsewhere", DosMove(full, into), 0);
    DosDelete("mvdir2\\A.Txt");
    DosDelete("mvdir2\\b.txt");
    DosDeleteDir("mvdir2\\sub");
    DosDeleteDir("mvdir2");
}

int main(void) {
    APIRET rc;
    HFILE hf;
    ULONG action;
    ULONG written;

    /* 1. Create a directory */
    rc = DosCreateDir("testdir", NULL);
    printf("DosCreateDir rc=%lu\n", rc);

    /* 2. Create a file in it */
    rc = DosOpen("testdir/testfile.txt", &hf, &action, 0, 0, 0x0012, 0x0012, NULL);
    if (rc == 0) {
        DosWrite(hf, "FS Ops Test", 11, &written);
        DosClose(hf);
        printf("Created testdir/testfile.txt\n");
    } else {
        printf("DosOpen failed rc=%lu\n", rc);
    }

    /* 3. Move/Rename the file */
    rc = DosMove("testdir/testfile.txt", "testdir/moved.txt");
    printf("DosMove rc=%lu\n", rc);

    /* 4. Delete the file */
    rc = DosDelete("testdir/moved.txt");
    printf("DosDelete rc=%lu\n", rc);

    /* 5. Remove the directory */
    rc = DosDeleteDir("testdir");
    printf("DosDeleteDir rc=%lu\n", rc);

    move_checks();
    printf("fs_ops_test: done %d/%d\n", passed, total);
    return passed == total ? 0 : 1;
}
