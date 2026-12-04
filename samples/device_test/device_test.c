/* SPDX-License-Identifier: GPL-3.0-or-later */
/* device_test.c - DosOpen of device names and of non-ASCII file names
   (code review 2026-12-04). NUL takes writes and reads as the end of data
   (also as C:\NUL.TXT) and is a character device to DosQueryHType; CON and
   KBD$ are the console; a file name whose seventh byte lies inside a
   codepage character opens (it used to end the process).
   Writes "device_test: <name>: ok" or "... FAIL got <v> want <v>", then
   "device_test: done <p>/<t>". */
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>

static int passed = 0, total = 0;

static void check(const char *what, ULONG got, ULONG want)
{
    total++;
    if (got == want) { passed++; printf("device_test: %s: ok\n", what); }
    else printf("device_test: %s: FAIL got %lx want %lx\n", what, got, want);
}

static APIRET open_existing(PSZ name, HFILE *hf, ULONG mode)
{
    ULONG action;
    return DosOpen(name, hf, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
                   mode | OPEN_SHARE_DENYNONE, NULL);
}

int main(void)
{
    /* "X", then a-umlaut, o-umlaut, u-umlaut in codepage 437 / 850. */
    static char umlauts[] = "X\x84\x94\x81.TXT";
    HFILE hf;
    ULONG action, n, type, attr;
    char  buf[16];

    setvbuf(stdout, NULL, _IONBF, 0);

    check("non-ASCII create", DosOpen((PSZ)umlauts, &hf, &action, 0, FILE_NORMAL,
          OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
          OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL), NO_ERROR);
    check("non-ASCII write", DosWrite(hf, "abc", 3, &n), NO_ERROR);
    DosClose(hf);
    check("non-ASCII reopen", open_existing((PSZ)umlauts, &hf, OPEN_ACCESS_READONLY), NO_ERROR);
    check("non-ASCII read", DosRead(hf, buf, sizeof buf, &n) == NO_ERROR ? n : 0xFFFF, 3);
    DosClose(hf);
    check("non-ASCII delete", DosDelete((PSZ)umlauts), NO_ERROR);

    check("NUL open", open_existing((PSZ)"NUL", &hf, OPEN_ACCESS_READWRITE), NO_ERROR);
    check("NUL write", DosWrite(hf, "discarded", 9, &n) == NO_ERROR ? n : 0xFFFF, 9);
    check("NUL read", DosRead(hf, buf, sizeof buf, &n) == NO_ERROR ? n : 0xFFFF, 0);
    check("NUL type", DosQueryHType(hf, &type, &attr) == NO_ERROR ? type : 0xFFFF, HANDTYPE_DEVICE);
    check("NUL attribute", attr, 4);
    check("NUL close", DosClose(hf), NO_ERROR);
    check("C:\\NUL.TXT open", open_existing((PSZ)"C:\\NUL.TXT", &hf, OPEN_ACCESS_WRITEONLY), NO_ERROR);
    DosClose(hf);

    check("CON open", open_existing((PSZ)"CON", &hf, OPEN_ACCESS_WRITEONLY), NO_ERROR);
    check("CON write", DosWrite(hf, "device_test: CON\r\n", 18, &n) == NO_ERROR ? n : 0xFFFF, 18);
    check("CON type", DosQueryHType(hf, &type, &attr) == NO_ERROR ? type : 0xFFFF, HANDTYPE_DEVICE);
    check("CON close", DosClose(hf), NO_ERROR);
    check("KBD$ open", open_existing((PSZ)"KBD$", &hf, OPEN_ACCESS_READONLY), NO_ERROR);
    DosClose(hf);

    printf("device_test: done %d/%d\n", passed, total);
    return passed == total ? 0 : 1;
}
