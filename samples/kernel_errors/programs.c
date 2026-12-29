/* SPDX-License-Identifier: GPL-3.0-or-later */
/* programs.c - the errors of the calls that find, look at and start
 * programs, with files this program writes: a header, and nothing in it. */
#include <string.h>
#include "kernel_errors.h"

#define FILE_P    "ERRPROG.EXE"
#define FOLDER    "ERRPROG.DIR"
#define NO_FILE   "ERRNONE.EXE"
/* More than the longest environment, 64 KB. */
#define TOO_LONG  0x11000
/* Far more flags than EXEC_* has. */
#define NO_FLAG   99

static char too_long[2 * CCHMAXPATH];

static APIRET run(ULONG flag, const char *env, const char *name)
{
    char fail[CCHMAXPATH];
    RESULTCODES result = { 0, 0 };
    return DosExecPgm(fail, sizeof fail, flag, NULL, (PSZ)env, &result, (PSZ)name);
}

static APIRET start(const char *name) { return run(EXEC_SYNC, NULL, name); }

static APIRET start_made(const char *signature, ULONG flags, ULONG bytes)
{
    module_file(FILE_P, signature, flags, bytes);
    return start(FILE_P);
}

static APIRET type(const char *name)
{
    ULONG flags;
    return DosQueryAppType((PSZ)name, &flags);
}

static APIRET type_made(const char *signature, ULONG flags, ULONG bytes)
{
    module_file(FILE_P, signature, flags, bytes);
    return type(FILE_P);
}

static void starting(void)
{
    HFILE hf;
    ULONG action;
    PVOID text;

    E(DosExecPgm, ERROR_INVALID_FUNCTION, "no such way to start one", run(NO_FLAG, NULL, NO_FILE));
    E(DosExecPgm, ERROR_FILE_NOT_FOUND, "neither here nor along the path", start(NO_FILE));
    E(DosExecPgm, ERROR_FILE_NOT_FOUND, "no such file", start("C:\\" NO_FILE));
    E(DosExecPgm, ERROR_FILE_NOT_FOUND, "a name that no file may have", start("ERR*NONE.EXE"));
    E(DosExecPgm, ERROR_PATH_NOT_FOUND, "no such folder", start("C:\\" FOLDER "\\" NO_FILE));
    E(DosExecPgm, ERROR_PATH_NOT_FOUND, "no such drive", start("Q:\\" NO_FILE));
    E(DosExecPgm, ERROR_FILENAME_EXCED_RANGE, "a name longer than a path", start(too_long));
    DosCreateDir((PSZ)FOLDER, NULL);
    E(DosExecPgm, ERROR_ACCESS_DENIED, "a folder", start(FOLDER));
    DosDeleteDir((PSZ)FOLDER);
    E(DosExecPgm, ERROR_INVALID_EXE_SIGNATURE, "a file that is no program", start_made("??", PROGRAM, MODULE_SIZE));
    E(DosExecPgm, ERROR_BAD_FORMAT, "a program cut short", start_made(OURS, PROGRAM, MODULE_SHORT));
    E(DosExecPgm, ERROR_BAD_EXE_FORMAT, "a 16-bit program", start_made("NE", PROGRAM, MODULE_SIZE));
    E(DosExecPgm, ERROR_INVALID_MODULETYPE, "a library", start_made(OURS, LIBRARY, MODULE_SIZE));
    E(DosExecPgm, ERROR_EXE_MARKED_INVALID, "a program with link errors", start_made(OURS, PROGRAM | LINK_ERRORS, MODULE_SIZE));

    module_file(FILE_P, OURS, PROGRAM, MODULE_SIZE);
    needs("DosAllocMem", DosAllocMem(&text, TOO_LONG, PAG_COMMIT | PAG_READ | PAG_WRITE));
    memset(text, 'A', TOO_LONG);
    E(DosExecPgm, ERROR_BAD_ENVIRONMENT, "an environment without an end", run(EXEC_SYNC, text, FILE_P));
    DosFreeMem(text);
    needs("DosOpen", DosOpen((PSZ)FILE_P, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
                             OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYREADWRITE, NULL));
    E(DosExecPgm, ERROR_SHARING_VIOLATION, "a file that is not to be read", start(FILE_P));
    E(DosQueryAppType, ERROR_SHARING_VIOLATION, "a file that is not to be read", type(FILE_P));
    DosClose(hf);
    /* Each one starts the next, until one is not started. */
    E(DosExecPgm, ERROR_NO_PROC_SLOTS, "too many programs, each started by the one before", nested() - OTHER_NOT_STARTED);
}

static void looking(void)
{
    E(DosQueryAppType, ERROR_FILE_NOT_FOUND, "neither here nor along the path", type("ERRNONE"));
    E(DosQueryAppType, ERROR_FILE_NOT_FOUND, "a name that no file may have", type("ERR*NONE.EXE"));
    E(DosQueryAppType, ERROR_PATH_NOT_FOUND, "no such folder", type("C:\\" FOLDER "\\" NO_FILE));
    E(DosQueryAppType, ERROR_INVALID_DRIVE, "no such drive", type("Q:\\" NO_FILE));
    E(DosQueryAppType, ERROR_FILENAME_EXCED_RANGE, "a name longer than a path", type(too_long));
    DosCreateDir((PSZ)FOLDER, NULL);
    E(DosQueryAppType, ERROR_OPEN_FAILED, "a folder", type(FOLDER));
    DosDeleteDir((PSZ)FOLDER);
    E(DosQueryAppType, ERROR_INVALID_EXE_SIGNATURE, "an empty file", type_made(OURS, PROGRAM, 0));
    E(DosQueryAppType, ERROR_BAD_FORMAT, "a program cut short", type_made(OURS, PROGRAM, MODULE_SHORT));
    E(DosQueryAppType, ERROR_EXE_MARKED_INVALID, "a program with link errors", type_made(OURS, PROGRAM | LINK_ERRORS, MODULE_SIZE));
    DosDelete((PSZ)FILE_P);
}

void programs(void)
{
    memset(too_long, 'A', sizeof too_long - 1);
    memcpy(too_long, "C:\\", 3);
    starting();
    looking();
}
