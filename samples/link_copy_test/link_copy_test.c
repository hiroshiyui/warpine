/* SPDX-License-Identifier: GPL-3.0-or-later */
/* link_copy_test.c - host links in a drive (code review 2026-12-08). The
   test that runs it puts in drive C: REAL.TXT ("linked data"), LINK.TXT a
   relative link to it, OUT.TXT a link to a file outside the drive, and
   .vol_label a link to another file outside it. DosCopy copies from and
   onto a link inside the drive (its target); a link out of the drive is
   neither copied nor changed (DosSetPathInfo), and the volume label is
   not written through a link. Writes "link_copy_test: <name>: ok" or
   "... FAIL got <v> want <v>", then "link_copy_test: done <p>/<t>". */
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>

static int passed = 0, total = 0;

static void check(const char *what, ULONG got, ULONG want)
{
    total++;
    if (got == want) { passed++; printf("link_copy_test: %s: ok\n", what); }
    else printf("link_copy_test: %s: FAIL got %lu want %lu\n", what, got, want);
}

/* An error, whichever: the call was refused. */
static void refused(const char *what, ULONG rc)
{
    total++;
    if (rc != NO_ERROR) { passed++; printf("link_copy_test: %s: ok (rc %lu)\n", what, rc); }
    else printf("link_copy_test: %s: FAIL it was done\n", what);
}

/* Whether file `name` holds exactly `text`. */
static ULONG holds(const char *name, const char *text)
{
    HFILE hf;
    ULONG action, n = 0;
    char buf[64];
    if (DosOpen((PSZ)name, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW,
                OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL) != NO_ERROR) return 0;
    DosRead(hf, buf, sizeof buf, &n);
    DosClose(hf);
    return n == strlen(text) && memcmp(buf, text, n) == 0;
}

static void write_file(const char *name, const char *text)
{
    HFILE hf;
    ULONG action, n;
    DosOpen((PSZ)name, &hf, &action, 0, FILE_NORMAL,
            OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
            OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL);
    DosWrite(hf, (PVOID)text, strlen(text), &n);
    DosClose(hf);
}

int main(void)
{
    FILESTATUS3 fs;
    VOLUMELABEL v;

    check("DosCopy from a link in the drive", DosCopy((PSZ)"C:\\LINK.TXT", (PSZ)"C:\\COPY.TXT", 0), NO_ERROR);
    check("-> its target's contents", holds("C:\\COPY.TXT", "linked data"), 1);
    write_file("C:\\NEW.TXT", "new data");
    check("DosCopy onto a link in the drive", DosCopy((PSZ)"C:\\NEW.TXT", (PSZ)"C:\\LINK.TXT", DCPY_EXISTING), NO_ERROR);
    check("-> its target written", holds("C:\\REAL.TXT", "new data"), 1);

    refused("DosCopy from a link out of the drive", DosCopy((PSZ)"C:\\OUT.TXT", (PSZ)"C:\\GOT.TXT", 0));
    check("-> nothing copied", holds("C:\\GOT.TXT", "secret"), 0);
    refused("DosCopy onto a link out of the drive", DosCopy((PSZ)"C:\\NEW.TXT", (PSZ)"C:\\OUT.TXT", DCPY_EXISTING));

    memset(&fs, 0, sizeof fs);
    fs.attrFile = FILE_READONLY;
    refused("DosSetPathInfo on a link out of the drive",
            DosSetPathInfo((PSZ)"C:\\OUT.TXT", FIL_STANDARD, &fs, sizeof fs, 0));

    memset(&v, 0, sizeof v);
    v.cch = 6;
    memcpy(v.szVolLabel, "LINKED", 6);
    refused("DosSetFSInfo's label through a link out of the drive", DosSetFSInfo(3, FSIL_VOLSER, &v, sizeof v));

    printf("link_copy_test: done %d/%d\n", passed, total);
    return passed == total ? 0 : 1;
}
