/* SPDX-License-Identifier: GPL-3.0-or-later */
/* file_rules_test.c - what the file calls answer (ADR-0247): a file one
   program has open, asked for by another (sharing modes, deleting, moving,
   its information). The program starts itself as the other one: "child OP
   NAME" does one call and ends with its return code. Writes
   "file_rules_test: <name>: ok" or "... FAIL got <v> want <v>", then
   "file_rules_test: done <p>/<t>". */
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <string.h>

#define NAME  "RULES.DAT"
#define OTHER "RULES2.DAT"

static int passed = 0, total = 0;
static CHAR program[CCHMAXPATH];

static void check(const char *what, ULONG got, ULONG want)
{
    total++;
    if (got == want) { passed++; printf("file_rules_test: %s: ok\n", what); }
    else printf("file_rules_test: %s: FAIL got %lu want %lu\n", what, got, want);
}

static APIRET open_as(const char *name, ULONG mode, PHFILE hf)
{
    ULONG action;
    return DosOpen((PSZ)name, hf, &action, 0, FILE_NORMAL,
                   OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_CREATE_IF_NEW, mode, NULL);
}

/* The other program: one call, its return code the program's. */
static APIRET child(char op, const char *name)
{
    HFILE hf;
    FILESTATUS3 st;
    APIRET rc;
    switch (op) {
    case 'R': rc = open_as(name, OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, &hf); break;
    case 'W': rc = open_as(name, OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, &hf); break;
    case 'N': rc = open_as(name, OPEN_ACCESS_READONLY | OPEN_SHARE_DENYWRITE, &hf); break;
    case 'D': return DosDelete((PSZ)name);
    case 'M': return DosMove((PSZ)name, (PSZ)OTHER);
    case 'Q': return DosQueryPathInfo((PSZ)name, FIL_STANDARD, &st, sizeof st);
    case 'S':
        memset(&st, 0, sizeof st);
        return DosSetPathInfo((PSZ)name, FIL_STANDARD, &st, sizeof st, 0);
    default: return 999;
    }
    if (rc == NO_ERROR) DosClose(hf);
    return rc;
}

/* What the other program gets for `op` on the file. */
static ULONG other(char op)
{
    CHAR args[CCHMAXPATH + 40], fail[40];
    RESULTCODES result = { 0, 0 };
    APIRET rc;
    int n = sprintf(args, "%s", program) + 1;
    n += sprintf(args + n, "child %c %s", op, NAME) + 1;
    args[n] = 0;
    rc = DosExecPgm(fail, sizeof fail, EXEC_SYNC, (PSZ)args, NULL, &result, (PSZ)program);
    return rc != NO_ERROR ? 10000 + rc : result.codeResult;
}

static void sharing(void)
{
    HFILE hf;
    DosDelete((PSZ)NAME);
    check("open to read, denying writing", open_as(NAME, OPEN_ACCESS_READONLY | OPEN_SHARE_DENYWRITE, &hf), NO_ERROR);
    check("-> another program reads it", other('R'), NO_ERROR);
    check("-> but does not write it", other('W'), ERROR_SHARING_VIOLATION);
    check("-> it reads its information", other('Q'), NO_ERROR);
    check("-> but does not change it", other('S'), ERROR_SHARING_VIOLATION);
    check("-> nor delete the file", other('D'), ERROR_SHARING_VIOLATION);
    check("-> nor move it", other('M'), ERROR_SHARING_VIOLATION);
    check("-> nor does the program itself", DosDelete((PSZ)NAME), ERROR_SHARING_VIOLATION);
    DosClose(hf);
    check("open to write, denying nothing", open_as(NAME, OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, &hf), NO_ERROR);
    check("-> another program writes it too", other('W'), NO_ERROR);
    check("-> but cannot deny writing", other('N'), ERROR_SHARING_VIOLATION);
    check("-> nor read its information", other('Q'), ERROR_SHARING_VIOLATION);
    DosClose(hf);
    check("open denying all", open_as(NAME, OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYREADWRITE, &hf), NO_ERROR);
    check("-> no other program reads it", other('R'), ERROR_SHARING_VIOLATION);
    DosClose(hf);
    check("closed: another program moves it", other('M'), NO_ERROR);
    check("-> it has its new name", DosDelete((PSZ)OTHER), NO_ERROR);
}

int main(int argc, char **argv)
{
    PTIB ptib;
    PPIB ppib;
    char *args;
    DosGetInfoBlocks(&ptib, &ppib);
    /* The arguments follow the program's name and its NUL. */
    args = ppib->pib_pchcmd + strlen(ppib->pib_pchcmd) + 1;
    if (strncmp(args, "child ", 6) == 0) return (int)child(args[6], args + 8);
    DosQueryModuleName(ppib->pib_hmte, sizeof program, program);
    sharing();
    printf("file_rules_test: done %d/%d\n", passed, total);
    return passed == total ? 0 : 1;
    (void)argc; (void)argv;
}
