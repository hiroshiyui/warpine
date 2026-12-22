/* SPDX-License-Identifier: GPL-3.0-or-later */
#define INCL_DOS
#define INCL_DOSERRORS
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

/* DosSetFSInfo's FSIL_VOLSER sets the current drive's volume label,
 * which DosQueryFSInfo reads back; a label over 11 characters is
 * ERROR_LABEL_TOO_LONG, one with a '*' ERROR_INVALID_NAME, level 1
 * ERROR_INVALID_LEVEL. The old label is put back. */
static void set_label(const char *text, APIRET *rc)
{
    VOLUMELABEL v;
    memset(&v, 0, sizeof(v));
    v.cch = (BYTE)strlen(text);
    memcpy(v.szVolLabel, text, v.cch < sizeof(v.szVolLabel) ? v.cch : sizeof(v.szVolLabel));
    *rc = DosSetFSInfo(0, FSIL_VOLSER, &v, sizeof(v));
}

static void label_checks(void)
{
    FSINFO      before, after;
    VOLUMELABEL v;
    APIRET      rc;
    char        old[12];
    check("DosQueryFSInfo FSIL_VOLSER", DosQueryFSInfo(0, FSIL_VOLSER, &before, sizeof(before)), 0);
    memcpy(old, before.vol.szVolLabel, sizeof(old));
    old[before.vol.cch < sizeof(old) ? before.vol.cch : sizeof(old) - 1] = '\0';
    set_label("SAMPLE", &rc);
    check("DosSetFSInfo FSIL_VOLSER", rc, 0);
    DosQueryFSInfo(0, FSIL_VOLSER, &after, sizeof(after));
    check("... the label read back", after.vol.cch == 6 && memcmp(after.vol.szVolLabel, "SAMPLE", 6) == 0, 1);
    memset(&v, 0, sizeof(v));
    v.cch = 12;
    check("a label of 12 characters", DosSetFSInfo(0, FSIL_VOLSER, &v, sizeof(v)), 154);
    set_label("A*B", &rc);
    check("a label with a '*'", rc, 123);
    check("level 1 cannot be set", DosSetFSInfo(0, FSIL_ALLOC, &v, sizeof(v)), 124);
    set_label(old, &rc);
    check("the old label back", rc, 0);
}

/* The FSQBUFFER2 DosQueryFSAttach fills: its type, 0 when the call fails. */
static ULONG attached(const char *name, ULONG ordinal, ULONG level, char *found)
{
    static ULONG buf[128];
    PFSQBUFFER2  q = (PFSQBUFFER2)buf;
    ULONG        cb = sizeof(buf);
    APIRET       rc = DosQueryFSAttach((PSZ)name, ordinal, level, q, &cb);
    found[0] = '\0';
    if (rc != 0) return 0x10000 + rc;
    strcpy(found, (char *)q->szName);
    return q->iType;
}

/* DosQueryFSAttach's levels: by name, the n-th drive, the n-th device. */
static void attach_checks(void)
{
    char  found[260], again[260];
    ULONG n, r, c_drives = 0, bad = 0;
    check("DosQueryFSAttach by name, its ordinal ignored", attached("C:", 99, FSAIL_QUERYNAME, found), FSAT_LOCALDRV);
    check("... names the drive", strcmp(found, "C:"), 0);
    for (n = 1; (r = attached("", n, FSAIL_DRVNUMBER, found)) == FSAT_LOCALDRV; n++) {
        if (strcmp(found, "C:") == 0) c_drives++;
        if (attached(found, 0, FSAIL_QUERYNAME, again) != FSAT_LOCALDRV || strcmp(found, again) != 0) bad++;
    }
    check("the drives by their places end with ERROR_NO_MORE_ITEMS", r, 0x10000 + ERROR_NO_MORE_ITEMS);
    check("... C: is there once", c_drives, 1);
    check("... each is found again by its name", bad, 0);
    for (n = 1, bad = 0; (r = attached("", n, FSAIL_DEVNUMBER, found)) == FSAT_CHARDEV; n++)
        if (attached(found, 0, FSAIL_QUERYNAME, again) != FSAT_CHARDEV || strcmp(found, again) != 0) bad++;
    check("the devices by their places end with ERROR_NO_MORE_ITEMS", r, 0x10000 + ERROR_NO_MORE_ITEMS);
    check("... there are some, each found again by its name", n > 1 && bad == 0, 1);
    check("... a level that is none", attached("C:", 1, 4, found), 0x10000 + ERROR_INVALID_LEVEL);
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
    label_checks();
    attach_checks();
    printf("fs_ops_test: done %d/%d\n", passed, total);
    return passed == total ? 0 : 1;
}
