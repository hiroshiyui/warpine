/* SPDX-License-Identifier: GPL-3.0-or-later */
/* file_rules_test.c - what the file calls answer (ADR-0247): a file one
   program has open, asked for by another (sharing modes, deleting, moving,
   its information); then what an open file's handle allows: how it is
   opened, its pointer and size, locks, its state, protected handles. The program starts itself as the other one: "child OP
   NAME" does one call and ends with its return code. Writes
   "file_rules_test: <name>: ok" or "... FAIL got <v> want <v>", then
   "file_rules_test: done <p>/<t>". */
#define INCL_DOS
#define INCL_LONGLONG
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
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

#define GO "\\SEM32\\RULES\\GO"

/* What a child does with the handle it was given by number. */
static APIRET inheritor(char op, HFILE hf)
{
    char two[2] = { 0, 0 };
    ULONG n = 0, state = 0, type = 0xFFFF, attr;
    HEV go = 0;
    APIRET rc;
    switch (op) {
    case 'r':
        /* The next two bytes, which the parent's pointer stands before. */
        rc = DosRead(hf, two, 2, &n);
        return rc != NO_ERROR ? rc : n == 2 && memcmp(two, "34", 2) == 0 ? 0 : 1001;
    case 's': rc = DosQueryFHState(hf, &state); return rc != NO_ERROR ? rc : state;
    case 'w':
        rc = DosQueryHType(hf, &type, &attr);
        if (rc != NO_ERROR || type != 0) return 1002;
        return DosWrite(hf, "child\r\n", 7, &n);
    case 'h':
        rc = DosOpenEventSem((PSZ)GO, &go);
        return rc != NO_ERROR ? rc : DosWaitEventSem(go, 20000);
    }
    return 999;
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
    default: return inheritor(op, (HFILE)atoi(name));
    }
    if (rc == NO_ERROR) DosClose(hf);
    return rc;
}

/* The other program started for `op`, with `what` for its file. */
static APIRET start(char op, const char *what, ULONG how, PRESULTCODES result)
{
    CHAR args[CCHMAXPATH + 40], fail[40];
    int n = sprintf(args, "%s", program) + 1;
    n += sprintf(args + n, "child %c %s", op, what) + 1;
    args[n] = 0;
    return DosExecPgm(fail, sizeof fail, how, (PSZ)args, NULL, result, (PSZ)program);
}

static ULONG other_with(char op, const char *what)
{
    RESULTCODES result = { 0, 0 };
    APIRET rc = start(op, what, EXEC_SYNC, &result);
    return rc != NO_ERROR ? 10000 + rc : result.codeResult;
}

/* What the other program gets for `op` on the file. */
static ULONG other(char op) { return other_with(op, NAME); }

/* What a child gets for `op` on the handle it inherits. */
static ULONG heir(char op, HFILE hf)
{
    char number[12];
    sprintf(number, "%lu", hf);
    return other_with(op, number);
}

static void sharing(void)
{
    HFILE hf;
    DosDelete((PSZ)NAME);
    check("open to read, denying writing", open_as(NAME, OPEN_ACCESS_READONLY | OPEN_SHARE_DENYWRITE | OPEN_FLAGS_NOINHERIT, &hf), NO_ERROR);
    check("-> another program reads it", other('R'), NO_ERROR);
    check("-> but does not write it", other('W'), ERROR_SHARING_VIOLATION);
    check("-> it reads its information", other('Q'), NO_ERROR);
    check("-> but does not change it", other('S'), ERROR_SHARING_VIOLATION);
    check("-> nor delete the file", other('D'), ERROR_SHARING_VIOLATION);
    check("-> nor move it", other('M'), ERROR_SHARING_VIOLATION);
    check("-> nor does the program itself", DosDelete((PSZ)NAME), ERROR_SHARING_VIOLATION);
    DosClose(hf);
    check("open to write, denying nothing", open_as(NAME, OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE | OPEN_FLAGS_NOINHERIT, &hf), NO_ERROR);
    check("-> another program writes it too", other('W'), NO_ERROR);
    check("-> but cannot deny writing", other('N'), ERROR_SHARING_VIOLATION);
    check("-> nor read its information", other('Q'), ERROR_SHARING_VIOLATION);
    DosClose(hf);
    check("open denying all", open_as(NAME, OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYREADWRITE | OPEN_FLAGS_NOINHERIT, &hf), NO_ERROR);
    check("-> no other program reads it", other('R'), ERROR_SHARING_VIOLATION);
    DosClose(hf);
    check("closed: another program moves it", other('M'), NO_ERROR);
    check("-> it has its new name", DosDelete((PSZ)OTHER), NO_ERROR);
}

/* DosOpen of NAME with everything given. */
static APIRET open_full(const char *name, ULONG size, ULONG attrs, ULONG flags, ULONG mode, PEAOP2 eas, PHFILE hf)
{
    ULONG action;
    return DosOpen((PSZ)name, hf, &action, size, attrs, flags, mode, eas);
}

#define MAKE  (OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS)
#define RW    (OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE)
#define NOBODYS_HANDLE  777

static ULONG size_of(HFILE hf)
{
    FILESTATUS3 st;
    return DosQueryFileInfo(hf, FIL_STANDARD, &st, sizeof st) == NO_ERROR ? st.cbFile : 0xFFFFFFFF;
}

static ULONG position(HFILE hf)
{
    ULONG at = 0xFFFFFFFF;
    DosSetFilePtr(hf, 0, FILE_CURRENT, &at);
    return at;
}

/* The bytes of the file's list of extended attributes. */
static ULONG ea_bytes(const char *name)
{
    FILESTATUS4 st;
    return DosQueryPathInfo((PSZ)name, FIL_QUERYEASIZE, &st, sizeof st) == NO_ERROR ? st.cbList : 0;
}

static void opening(void)
{
    HFILE hf;
    FILESTATUS3 st;
    EAOP2 op;
    static ULONG list[16];
    PFEA2LIST eas = (PFEA2LIST)list;

    DosDelete((PSZ)NAME);
    check("no sharing mode", open_full(NAME, 0, 0, MAKE, OPEN_ACCESS_READWRITE, NULL, &hf), ERROR_INVALID_PARAMETER);
    check("no such access mode", open_full(NAME, 0, 0, MAKE, 3 | OPEN_SHARE_DENYNONE, NULL, &hf), ERROR_INVALID_ACCESS);
    check("a reserved mode bit", open_full(NAME, 0, 0, MAKE, RW | 0x0800, NULL, &hf), ERROR_INVALID_PARAMETER);
    check("a reserved attribute", open_full(NAME, 0, 0x40, MAKE, RW, NULL, &hf), ERROR_INVALID_PARAMETER);
    check("no such action", open_full(NAME, 0, 0, 0x13, RW, NULL, &hf), ERROR_INVALID_PARAMETER);
    check("a size for a file only read", open_full(NAME, 100, 0, MAKE, OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL, &hf),
          ERROR_INVALID_PARAMETER);
    check("the drive itself", open_full("C:", 0, 0, OPEN_ACTION_OPEN_IF_EXISTS, RW | OPEN_FLAGS_DASD, NULL, &hf), ERROR_ACCESS_DENIED);
    check("-> none of them made the file", DosDelete((PSZ)NAME), ERROR_FILE_NOT_FOUND);
    check("a file that is not there", open_full(NAME, 0, 0, OPEN_ACTION_OPEN_IF_EXISTS, RW, NULL, &hf), ERROR_FILE_NOT_FOUND);
    check("a folder that is not there", open_full("NOFOLDER\\X", 0, 0, OPEN_ACTION_OPEN_IF_EXISTS, RW, NULL, &hf), ERROR_PATH_NOT_FOUND);

    memset(list, 0, sizeof list);
    eas->list[0].cbName = 4;
    eas->list[0].cbValue = 3;
    memcpy(eas->list[0].szName, "RULE\0abc", 8);
    eas->cbList = 4 + 8 + 5 + 3;
    op.fpGEA2List = NULL; op.fpFEA2List = eas; op.oError = 0;
    check("made with a size, attributes and an EA", open_full(NAME, 100, FILE_HIDDEN, MAKE, RW, &op, &hf), NO_ERROR);
    check("-> its size", size_of(hf), 100);
    DosClose(hf);
    DosQueryPathInfo((PSZ)NAME, FIL_STANDARD, &st, sizeof st);
    check("-> its attributes", st.attrFile & (FILE_HIDDEN | FILE_SYSTEM), FILE_HIDDEN);
    check("-> its EA", ea_bytes(NAME) > 4, 1);
    check("there already", open_full(NAME, 0, 0, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_FAIL_IF_EXISTS, RW, NULL, &hf), ERROR_OPEN_FAILED);
    check("replaced", open_full(NAME, 0, FILE_NORMAL, MAKE, RW, NULL, &hf), NO_ERROR);
    check("-> its size", size_of(hf), 0);
    DosClose(hf);
    check("-> the EA is gone", ea_bytes(NAME), 4);
}

static void pointer_and_size(HFILE hf)
{
    HFILE reader, writer;
    HPIPE rp, wp;
    ULONG n, at;
    LONGLONG far_at;
    FILESTATUS3 st;
    char buf[8];

    DosWrite(hf, "0123456789", 10, &n);
    check("before the start", DosSetFilePtr(hf, -11, FILE_END, &at), ERROR_NEGATIVE_SEEK);
    check("-> the pointer stays", position(hf), 10);
    check("no such method", DosSetFilePtr(hf, 0, 3, &at), ERROR_INVALID_FUNCTION);
    check("a position past 4 GB", DosSetFilePtrL(hf, 5000000000LL, FILE_BEGIN, &far_at), NO_ERROR);
    check("-> has no 32-bit answer", DosSetFilePtr(hf, 1, FILE_CURRENT, &at), ERROR_NEGATIVE_SEEK);
    check("-> the pointer stays there", DosSetFilePtrL(hf, 0, FILE_CURRENT, &far_at) == NO_ERROR && far_at == 5000000000LL, 1);
    DosSetFilePtr(hf, 0, FILE_BEGIN, &at);
    check("a size the disk has no room for", DosSetFileSizeL(hf, 1LL << 60), ERROR_DISK_FULL);
    check("-> the size stays", size_of(hf), 10);
    check("no such handle", DosSetFilePtr(NOBODYS_HANDLE, 0, FILE_BEGIN, &at), ERROR_INVALID_HANDLE);
    DosCreatePipe(&rp, &wp, 0);
    check("a pipe has no pointer", DosSetFilePtr(rp, 0, FILE_BEGIN, &at), ERROR_SEEK_ON_DEVICE);
    check("nor does its reading end write", DosWrite(rp, "x", 1, &n), ERROR_ACCESS_DENIED);
    check("nor its writing end read", DosRead(wp, buf, 1, &n), ERROR_ACCESS_DENIED);
    DosClose(rp); DosClose(wp);

    open_as(NAME, OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, &reader);
    open_as(NAME, OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, &writer);
    memset(&st, 0, sizeof st);
    check("a reader does not write", DosWrite(reader, "x", 1, &n), ERROR_ACCESS_DENIED);
    check("nor set the size", DosSetFileSize(reader, 1), ERROR_ACCESS_DENIED);
    check("nor the information", DosSetFileInfo(reader, FIL_STANDARD, &st, sizeof st), ERROR_ACCESS_DENIED);
    check("a writer does not read", DosRead(writer, buf, 1, &n), ERROR_ACCESS_DENIED);
    check("nor the information", DosQueryFileInfo(writer, FIL_STANDARD, &st, sizeof st), ERROR_ACCESS_DENIED);
    check("information cut short", DosSetFileInfo(writer, FIL_STANDARD, &st, sizeof st - 1), ERROR_INSUFFICIENT_BUFFER);
    check("written to the disk", DosResetBuffer(writer), NO_ERROR);
    check("a function no device has", DosDevIOCtl(writer, 1, 1, NULL, 0, NULL, NULL, 0, NULL), ERROR_INVALID_FUNCTION);
    check("nor an unopened one", DosDevIOCtl(NOBODYS_HANDLE, 1, 1, NULL, 0, NULL, NULL, 0, NULL), ERROR_INVALID_HANDLE);
    DosClose(reader); DosClose(writer);
}

static HFILE waiting_handle;
static FILELOCK waited_for;
static volatile APIRET waited;

static void APIENTRY wait_for_lock(ULONG unused)
{
    FILELOCK none = { 0, 0 };
    waited = DosSetFileLocks(waiting_handle, &none, &waited_for, 20000, 0);
    (void)unused;
}

static void locks(HFILE a)
{
    HFILE b;
    FILELOCK none = { 0, 0 }, first = { 0, 4 }, part = { 0, 2 };
    ULONG n, tries = 0;
    TID tid;
    char buf[4];
    enum { SHARED = 1, ATOMIC = 2 };

    open_as(NAME, RW, &b);
    check("nothing to lock", DosSetFileLocks(a, &none, &none, 0, 0), ERROR_LOCK_VIOLATION);
    check("a reserved flag", DosSetFileLocks(a, &none, &first, 0, 4), ERROR_INVALID_PARAMETER);
    check("unlocking what is not locked", DosSetFileLocks(a, &first, &none, 0, 0), ERROR_LOCK_VIOLATION);
    check("a shared lock", DosSetFileLocks(a, &none, &first, 0, SHARED), NO_ERROR);
    check("-> another shares it", DosSetFileLocks(b, &none, &first, 0, SHARED), NO_ERROR);
    check("-> its holder does not write there", DosWrite(a, "x", 1, &n), ERROR_LOCK_VIOLATION);
    check("-> nor makes it its own", DosSetFileLocks(a, &first, &first, 0, ATOMIC), ERROR_LOCK_VIOLATION);
    check("-> a part is not unlocked", DosSetFileLocks(b, &part, &none, 0, 0), ERROR_LOCK_VIOLATION);
    check("-> the whole is", DosSetFileLocks(b, &first, &none, 0, 0), NO_ERROR);
    check("made its own in one step", DosSetFileLocks(a, &first, &first, 0, ATOMIC), NO_ERROR);
    check("-> not of two ranges", DosSetFileLocks(a, &first, &part, 0, ATOMIC), ERROR_INVALID_PARAMETER);
    check("-> no other reads there", DosRead(b, buf, 1, &n), ERROR_LOCK_VIOLATION);
    check("-> nor cuts it off", DosSetFileSize(b, 2), ERROR_LOCK_VIOLATION);
    check("-> nor waits for ever", DosSetFileLocks(b, &none, &part, 50, 0), ERROR_LOCK_VIOLATION);
    check("nobody waits for a lock", DosCancelLockRequest(b, &part), ERROR_CANCEL_VIOLATION);
    waiting_handle = b;
    waited_for = part;
    waited = 9999;
    DosCreateThread(&tid, wait_for_lock, 0, 0, 65536);
    while (DosCancelLockRequest(b, &part) != NO_ERROR && tries++ < 500) DosSleep(10);
    DosWaitThread(&tid, DCWW_WAIT);
    check("a waiting request cancelled", waited, ERROR_INTERRUPT);
    check("unlocked", DosSetFileLocks(a, &first, &none, 0, 0), NO_ERROR);
    DosClose(b);
}

static void states(HFILE hf)
{
    HFILE copy, lone;
    HPIPE rp, wp;
    ULONG state = 0, n, lock, action, tries;
    LISTIO io[2];
    char buf[4];

    check("the state of a handle", DosQueryFHState(hf, &state), NO_ERROR);
    check("-> how it was opened", state & 0x77, RW);
    check("the access cannot be set", DosSetFHState(hf, OPEN_ACCESS_READWRITE), ERROR_INVALID_PARAMETER);
    check("write-through can", DosSetFHState(hf, OPEN_FLAGS_WRITE_THROUGH), NO_ERROR);
    DosQueryFHState(hf, &state);
    check("-> and is told", state & 0xFFFF, RW | OPEN_FLAGS_WRITE_THROUGH);
    check("no such handle's state", DosQueryFHState(NOBODYS_HANDLE, &state), ERROR_INVALID_HANDLE);
    copy = NOBODYS_HANDLE;
    check("a duplicate at no handle's number", DosDupHandle(hf, &copy), ERROR_INVALID_TARGET_HANDLE);

    memset(io, 0, sizeof io);
    io[0].hFile = NOBODYS_HANDLE; io[0].CmdFlag = LISTIO_READ | FILE_BEGIN; io[0].pBuffer = buf; io[0].NumBytes = 1;
    io[1] = io[0]; io[1].hFile = hf;
    check("a list in order", DosListIO(LISTIO_ORDERED, 2, io), ERROR_INVALID_HANDLE);
    check("-> ends where it fails", io[1].Actual, 0);
    DosListIO(LISTIO_UNORDERED, 2, io);
    check("in any order it does not", io[1].Actual, 1);

    check("a protected handle", DosProtectOpen((PSZ)NAME, &lone, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
          RW | OPEN_FLAGS_PROTECTED_HANDLE, NULL, &lock), NO_ERROR);
    check("-> takes no plain call", DosRead(lone, buf, 1, &n), ERROR_ACCESS_DENIED);
    check("-> is not closed by one", DosClose(lone), ERROR_ACCESS_DENIED);
    check("-> nor by a wrong lock", DosProtectClose(lone, lock + 1), ERROR_ACCESS_DENIED);
    check("-> its own reads", DosProtectRead(lone, buf, 1, &n, lock), NO_ERROR);
    check("-> and closes it", DosProtectClose(lone, lock), NO_ERROR);
    check("one not protected", DosProtectOpen((PSZ)NAME, &lone, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
          RW, NULL, &lock), NO_ERROR);
    check("-> has no lock", lock, 0);
    check("-> plain calls take it", DosClose(lone), NO_ERROR);

    /* Pipes are open files too. */
    for (tries = 0; tries < 2000; tries++)
        if ((n = DosCreatePipe(&rp, &wp, 0)) != NO_ERROR) break;
    check("pipes until no handle is left", n, ERROR_TOO_MANY_OPEN_FILES);
}

static void inheriting(void)
{
    HFILE hf, copy = 0xFFFFFFFF, saved = 0xFFFFFFFF, out = 1, lone;
    ULONG n, action, lock;
    HEV go;
    PID pid;
    RESULTCODES result = { 0, 0 };
    char number[12];

    open_full(NAME, 0, FILE_NORMAL, MAKE, RW, NULL, &hf);
    DosWrite(hf, "0123456789", 10, &n);
    DosSetFilePtr(hf, 3, FILE_BEGIN, &n);
    check("a child reads on in the parent's file", heir('r', hf), NO_ERROR);
    check("-> and the parent after it", position(hf), 5);
    DosSetFilePtr(hf, 3, FILE_BEGIN, &n);
    DosDupHandle(hf, &copy);
    check("a duplicate is inherited too", heir('r', copy), NO_ERROR);
    check("-> with the same pointer", position(hf), 5);
    DosClose(copy);
    DosSetFHState(hf, OPEN_FLAGS_WRITE_THROUGH);
    check("write-through is not inherited", heir('s', hf), RW);
    DosSetFHState(hf, OPEN_FLAGS_NOINHERIT);
    check("a handle kept back", heir('r', hf), ERROR_INVALID_HANDLE);
    DosSetFHState(hf, 0);
    DosProtectOpen((PSZ)NAME, &lone, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS, RW | OPEN_FLAGS_PROTECTED_HANDLE, NULL, &lock);
    check("a protected handle", heir('r', lone), ERROR_INVALID_HANDLE);
    DosProtectClose(lone, lock);

    /* prog > file: the child's standard output is the file. */
    DosSetFileSize(hf, 0);
    DosSetFilePtr(hf, 0, FILE_BEGIN, &n);
    fflush(stdout);
    DosDupHandle(1, &saved);
    DosDupHandle(hf, &out);
    n = heir('w', 1);
    DosDupHandle(saved, &out);
    DosClose(saved);
    check("standard output as a file", n, NO_ERROR);
    check("-> written there", size_of(hf), 7);

    /* The file stays open while the child has it. */
    DosCreateEventSem((PSZ)GO, &go, 0, FALSE);
    sprintf(number, "%lu", hf);
    check("a child that goes on", start('h', number, EXEC_ASYNCRESULT, &result), NO_ERROR);
    DosClose(hf);
    check("-> keeps the file open", DosDelete((PSZ)NAME), ERROR_SHARING_VIOLATION);
    DosPostEventSem(go);
    DosWaitChild(DCWA_PROCESS, DCWW_WAIT, &result, &pid, result.codeTerminate);
    check("-> until it ends", DosDelete((PSZ)NAME), NO_ERROR);
    DosCloseEventSem(go);
}

/* The first bytes of file `name` are `text`, and no more. */
static int holds(const char *name, const char *text)
{
    char buf[64];
    HFILE hf;
    ULONG n = 0;
    if (open_as(name, OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, &hf) != NO_ERROR) return 0;
    DosRead(hf, buf, sizeof buf, &n);
    DosClose(hf);
    return n == strlen(text) && memcmp(buf, text, n) == 0;
}

static void put(const char *name, const char *text)
{
    HFILE hf;
    ULONG n;
    if (open_full(name, 0, FILE_NORMAL, MAKE, RW, NULL, &hf) != NO_ERROR) return;
    DosWrite(hf, (PVOID)text, strlen(text), &n);
    DosClose(hf);
}

#define COPY "RULES2.DAT"

static APIRET copy(const char *from, const char *to, ULONG option) { return DosCopy((PSZ)from, (PSZ)to, option); }

static void copying(void)
{
    FILESTATUS3 was, is;
    HFILE hf;

    put(NAME, "new");
    DosQueryPathInfo((PSZ)NAME, FIL_STANDARD, &was, sizeof was);
    was.fdateLastWrite.year = 19; was.fdateLastWrite.month = 12; was.fdateLastWrite.day = 31;
    DosSetPathInfo((PSZ)NAME, FIL_STANDARD, &was, sizeof was, 0);
    check("a copy", copy(NAME, COPY, 0), NO_ERROR);
    DosQueryPathInfo((PSZ)COPY, FIL_STANDARD, &is, sizeof is);
    check("-> its date", is.fdateLastWrite.year * 10000 + is.fdateLastWrite.month * 100 + is.fdateLastWrite.day, 191231);
    put(COPY, "old");
    check("onto a file that is there", copy(NAME, COPY, 0), ERROR_ACCESS_DENIED);
    check("-> which stays", holds(COPY, "old"), 1);
    check("appended", copy(NAME, COPY, DCPY_APPEND), NO_ERROR);
    check("-> behind it", holds(COPY, "oldnew"), 1);
    check("replaced", copy(NAME, COPY, DCPY_EXISTING), NO_ERROR);
    check("-> by the source", holds(COPY, "new"), 1);
    check("an unknown option", copy(NAME, COPY, 8), ERROR_INVALID_PARAMETER);
    check("no such source", copy("NOFILE", COPY, DCPY_EXISTING), ERROR_FILE_NOT_FOUND);
    check("into a folder that is not there", copy(NAME, "NOFOLDER\\X", 0), ERROR_PATH_NOT_FOUND);
    is.attrFile = FILE_READONLY;
    DosSetPathInfo((PSZ)COPY, FIL_STANDARD, &is, sizeof is, 0);
    check("onto a read-only file", copy(NAME, COPY, DCPY_EXISTING), ERROR_ACCESS_DENIED);
    is.attrFile = FILE_NORMAL;
    DosSetPathInfo((PSZ)COPY, FIL_STANDARD, &is, sizeof is, 0);
    open_as(NAME, OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYREADWRITE, &hf);
    check("a file nobody may read", copy(NAME, COPY, DCPY_EXISTING), ERROR_SHARING_VIOLATION);
    check("-> nor may it be replaced", copy(COPY, NAME, DCPY_EXISTING), ERROR_SHARING_VIOLATION);
    DosClose(hf);
    check("to the NUL device", copy(NAME, "NUL", 0), NO_ERROR);

    DosCreateDir((PSZ)"RULES.DIR", NULL);
    DosCreateDir((PSZ)"RULES.DIR\\SUB", NULL);
    put("RULES.DIR\\ONE", "1");
    put("RULES.DIR\\SUB\\TWO", "2");
    check("a folder", copy("RULES.DIR", "RULES.NEW", 0), NO_ERROR);
    check("-> with its files", holds("RULES.NEW\\ONE", "1"), 1);
    check("-> and its folders", holds("RULES.NEW\\SUB\\TWO", "2"), 1);
    put("RULES.NEW\\ONE", "mine");
    DosDelete((PSZ)"RULES.NEW\\SUB\\TWO");
    check("again, onto it", copy("RULES.DIR", "RULES.NEW", 0), NO_ERROR);
    check("-> what is there stays", holds("RULES.NEW\\ONE", "mine"), 1);
    check("-> what is not comes", holds("RULES.NEW\\SUB\\TWO", "2"), 1);
    check("replacing", copy("RULES.DIR", "RULES.NEW", DCPY_EXISTING), NO_ERROR);
    check("-> what is there too", holds("RULES.NEW\\ONE", "1"), 1);
    check("into itself", copy("RULES.DIR", "RULES.DIR\\SUB\\DIR", 0), ERROR_DIRECTORY);
    check("onto a file", copy("RULES.DIR", NAME, DCPY_EXISTING), ERROR_DIRECTORY);
    check("a folder to a device", copy("RULES.DIR", "NUL", 0), ERROR_DIRECTORY);
    DosDelete((PSZ)"RULES.DIR\\ONE"); DosDelete((PSZ)"RULES.DIR\\SUB\\TWO");
    DosDeleteDir((PSZ)"RULES.DIR\\SUB"); DosDeleteDir((PSZ)"RULES.DIR");
    DosDelete((PSZ)"RULES.NEW\\ONE"); DosDelete((PSZ)"RULES.NEW\\SUB\\TWO");
    DosDeleteDir((PSZ)"RULES.NEW\\SUB"); DosDeleteDir((PSZ)"RULES.NEW");
    DosDelete((PSZ)COPY); DosDelete((PSZ)NAME);
}

static APIRET edit(const char *source, const char *with, char *target, ULONG size)
{
    return DosEditName(1, (PSZ)source, (PSZ)with, (PBYTE)target, size);
}

/* The first name DosFindFirst has for `pattern`, "" for none. */
static const char *first(const char *pattern)
{
    static FILEFINDBUF3 found;
    HDIR dir = HDIR_CREATE;
    ULONG one = 1;
    if (DosFindFirst((PSZ)pattern, &dir, FILE_NORMAL, &found, sizeof found, &one, FIL_STANDARD) != NO_ERROR) return "";
    DosFindClose(dir);
    return found.achName;
}

static void naming(void)
{
    char longest[300], target[64];
    FILESTATUS3 st;
    HFILE hf;

    memset(longest, 'x', sizeof longest);
    longest[255] = 0;
    check("a name of 255 bytes", open_full(longest, 0, FILE_NORMAL, MAKE, RW, NULL, &hf), ERROR_FILENAME_EXCED_RANGE);
    check("-> nor asked about", DosQueryPathInfo((PSZ)longest, FIL_STANDARD, &st, sizeof st), ERROR_FILENAME_EXCED_RANGE);
    check("-> nor deleted", DosDelete((PSZ)longest), ERROR_FILENAME_EXCED_RANGE);
    longest[254] = 0;
    check("one of 254", open_full(longest, 0, FILE_NORMAL, MAKE, RW, NULL, &hf), NO_ERROR);
    DosClose(hf);
    check("-> is there", DosDelete((PSZ)longest), NO_ERROR);
    memset(longest, 'x', sizeof longest); longest[130] = '\\'; longest[259] = 0;
    check("a path of 260 bytes", DosDelete((PSZ)longest), ERROR_FILENAME_EXCED_RANGE);

    check("a new name with a wildcard", open_full("RULE*", 0, FILE_NORMAL, MAKE, RW, NULL, &hf), ERROR_INVALID_NAME);
    check("a folder's", DosCreateDir((PSZ)"RULE|S", NULL), ERROR_INVALID_NAME);
    check("a device's name", DosCreateDir((PSZ)"COM1", NULL), ERROR_ACCESS_DENIED);
    put("RULES.. ", "dots");
    check("dots at the end", holds("RULES", "dots"), 1);
    check("a name that is there", DosCreateDir((PSZ)"RULES", NULL), ERROR_ACCESS_DENIED);

    check("a question mark for nothing", strcmp(first("RULE???."), "RULES"), 0);
    check("a dot for a name without one", strcmp(first("RUL*."), "RULES"), 0);
    check("-> and *.*", strcmp(first("RULES*.*"), "RULES"), 0);
    DosDelete((PSZ)"RULES");

    check("no folder to delete in", DosDelete((PSZ)"NOFOLDER\\X"), ERROR_PATH_NOT_FOUND);
    check("-> to ask in", DosQueryPathInfo((PSZ)"NOFOLDER\\X", FIL_STANDARD, &st, sizeof st), ERROR_PATH_NOT_FOUND);
    check("-> to move from", DosMove((PSZ)"NOFOLDER\\X", (PSZ)"X"), ERROR_PATH_NOT_FOUND);
    check("-> to remove one from", DosDeleteDir((PSZ)"NOFOLDER\\X"), ERROR_PATH_NOT_FOUND);

    check("a name edited", edit("file.txt", "*E.TMP", target, sizeof target), NO_ERROR);
    check("-> up to the letter", strcmp(target, "filE.TMP"), 0);
    edit("a.b.c", "*.*", target, sizeof target);
    check("-> all the rest", strcmp(target, "a.b.c"), 0);
    check("a level there is not", DosEditName(2, (PSZ)"a", (PSZ)"b", (PBYTE)target, sizeof target), ERROR_INVALID_PARAMETER);
    check("a path", edit("A\\B", "*", target, sizeof target), ERROR_INVALID_NAME);
}

/* One attribute `name` = "v", or the question for it, in a list of its own. */
static struct { ULONG cbList, oNext; BYTE fEA, cbName; USHORT cbValue; char text[24]; } fea;
static struct { ULONG cbList, oNext; BYTE cbName; char name[23]; } gea;
static EAOP2 eaop;

static EAOP2 *one_ea(const char *name)
{
    ULONG len = strlen(name);
    memset(&fea, 0, sizeof fea);
    fea.cbList = 12 + len + 2;
    fea.cbName = (BYTE)len;
    fea.cbValue = 1;
    strcpy(fea.text, name);
    fea.text[len + 1] = 'v';
    memset(&gea, 0, sizeof gea);
    gea.cbList = 9 + len + 1;
    gea.cbName = (BYTE)len;
    strcpy(gea.name, name);
    eaop.fpGEA2List = (PGEA2LIST)&gea;
    eaop.fpFEA2List = (PFEA2LIST)&fea;
    eaop.oError = 0;
    return &eaop;
}

static APIRET enumerate(const char *path, ULONG from, ULONG room, ULONG *count)
{
    static ULONG buffer[64];
    *count = 0xFFFFFFFF;
    return DosEnumAttribute(ENUMEA_REFTYPE_PATH, (PVOID)path, from, buffer, room, count, ENUMEA_LEVEL_NO_VALUE);
}

static APIRET find(const char *pattern, ULONG attributes, HDIR dir)
{
    static FILEFINDBUF3 found;
    ULONG one = 1;
    APIRET rc = DosFindFirst((PSZ)pattern, &dir, attributes, &found, sizeof found, &one, FIL_STANDARD);
    if (rc == NO_ERROR) DosFindClose(dir);
    return rc;
}

static void describing(void)
{
    static FILEFINDBUF3 found;
    FILESTATUS3 st;
    char dir[CCHMAXPATH], info[32];
    ULONG n, one = 1, disk, map;

    check("a folder with a bad attribute name", DosCreateDir((PSZ)"RULES.D", one_ea("A*B")), ERROR_INVALID_EA_NAME);
    check("-> told where", eaop.oError, 4);
    check("-> is not made", DosDeleteDir((PSZ)"RULES.D"), ERROR_FILE_NOT_FOUND);
    one_ea("A.B");
    fea.cbName = 60;
    check("with a list cut short", DosCreateDir((PSZ)"RULES.D", &eaop), ERROR_EA_LIST_INCONSISTENT);
    check("-> is not made", DosDeleteDir((PSZ)"RULES.D"), ERROR_FILE_NOT_FOUND);
    check("with a good one", DosCreateDir((PSZ)"RULES.D", one_ea("Rule.One")), NO_ERROR);
    check("one attribute", enumerate("RULES.D", 1, 256, &n) == NO_ERROR && n == 1, 1);
    check("-> its other case is the same", DosSetPathInfo((PSZ)"RULES.D", FIL_QUERYEASIZE, one_ea("RULE.ONE"), sizeof eaop, 0), NO_ERROR);
    check("-> still one", enumerate("RULES.D", 1, 256, &n) == NO_ERROR && n == 1, 1);
    check("attribute 0", enumerate("RULES.D", 0, 256, &n), ERROR_INVALID_PARAMETER);
    check("no room for the first", enumerate("RULES.D", 1, 8, &n), ERROR_BUFFER_OVERFLOW);
    check("past the last", enumerate("RULES.D", 2, 8, &n) == NO_ERROR && n == 0, 1);
    check("those of no file", enumerate("RULES.X", 1, 256, &n), ERROR_FILE_NOT_FOUND);
    one_ea("RULE.ONE");
    fea.cbList = 8;
    check("no room for a value", DosQueryPathInfo((PSZ)"RULES.D", FIL_QUERYEASFROMLIST, &eaop, sizeof eaop), ERROR_BUFFER_OVERFLOW);
    check("-> how much there is", fea.cbList >= 4 + 8 + 9 + 1, 1);
    one_ea("A?");
    fea.cbList = sizeof fea;
    check("a bad name asked for", DosQueryPathInfo((PSZ)"RULES.D", FIL_QUERYEASFROMLIST, &eaop, sizeof eaop), ERROR_INVALID_EA_NAME);
    check("asked of no file", DosQueryPathInfo((PSZ)"RULES.X", FIL_QUERYEASFROMLIST, one_ea("A"), sizeof eaop), ERROR_FILE_NOT_FOUND);

    DosQueryPathInfo((PSZ)"RULES.D", FIL_STANDARD, &st, sizeof st);
    check("a short buffer to set", DosSetPathInfo((PSZ)"RULES.D", FIL_STANDARD, &st, sizeof st - 1, 0), ERROR_INSUFFICIENT_BUFFER);
    check("an unknown option", DosSetPathInfo((PSZ)"RULES.D", FIL_STANDARD, &st, sizeof st, 1), ERROR_INVALID_PARAMETER);

    put("RULES.D\\F", "f");
    check("a folder that is not empty", DosDeleteDir((PSZ)"RULES.D"), ERROR_ACCESS_DENIED);
    DosDelete((PSZ)"RULES.D\\F");

    check("a reserved attribute", find("*", 0x40, HDIR_CREATE), ERROR_INVALID_PARAMETER);
    put("RULES.F", "f");
    check("only folders", find("RULES.F", MUST_HAVE_DIRECTORY | FILE_DIRECTORY, HDIR_CREATE), ERROR_NO_MORE_FILES);
    check("-> are found", find("RULES.D", MUST_HAVE_DIRECTORY | FILE_DIRECTORY, HDIR_CREATE), NO_ERROR);
    check("-> not without leave", find("RULES.D", 0x1000, HDIR_CREATE), ERROR_NO_MORE_FILES);
    DosDelete((PSZ)"RULES.F");
    check("a search that is none", find("*", FILE_NORMAL, 999), ERROR_INVALID_HANDLE);
    check("-> has no next", DosFindNext(999, &found, sizeof found, &one), ERROR_INVALID_HANDLE);

    DosSetCurrentDir((PSZ)"RULES.D");
    n = 7;
    check("no room for the folder's name", DosQueryCurrentDir(0, (PBYTE)dir, &n), ERROR_BUFFER_OVERFLOW);
    check("-> 8 needed", n, 8);
    check("-> are enough", DosQueryCurrentDir(0, (PBYTE)dir, &n), NO_ERROR);
    check("-> 7 of them the name", n == 7 && strcmp(dir, "RULES.D") == 0, 1);
    DosSetCurrentDir((PSZ)"\\");
    check("a folder removed", DosDeleteDir((PSZ)"RULES.D"), NO_ERROR);

    DosQueryCurrentDisk(&disk, &map);
    check("a level of no drive", DosQueryFSInfo(disk, 9, info, sizeof info), ERROR_INVALID_LEVEL);
    info[0] = 5;
    check("a label cut short", DosSetFSInfo(disk, FSIL_VOLSER, info, 3), ERROR_INSUFFICIENT_BUFFER);
    n = 0;
    check("the largest attributes, no room", DosFSCtl(NULL, 0, &n, NULL, 0, NULL, FSCTL_MAX_EASIZE, (PSZ)"C:", -1, FSCTL_PATHNAME), ERROR_BUFFER_OVERFLOW);
    check("-> what they need", n, sizeof(EASIZEBUF));
    check("-> room", DosFSCtl(info, sizeof info, &n, NULL, 0, NULL, FSCTL_MAX_EASIZE, (PSZ)"HPFS", -1, FSCTL_FSDNAME), NO_ERROR);
    check("-> 64 KB together", ((PEASIZEBUF)info)->cbMaxEAListSize, 65536);
    check("another function", DosFSCtl(info, sizeof info, &n, NULL, 0, NULL, 1 /* FSCTL_ERROR_INFO */, (PSZ)"C:", -1, FSCTL_PATHNAME), ERROR_INVALID_FUNCTION);
    check("of no handle", DosFSCtl(info, sizeof info, &n, NULL, 0, NULL, FSCTL_MAX_EASIZE, NULL, 999, FSCTL_HANDLE), ERROR_INVALID_HANDLE);
    check("of no file system", DosFSCtl(info, sizeof info, &n, NULL, 0, NULL, FSCTL_MAX_EASIZE, (PSZ)"NOFS", -1, FSCTL_FSDNAME), ERROR_INVALID_FSD_NAME);
    check("by no method", DosFSCtl(info, sizeof info, &n, NULL, 0, NULL, FSCTL_MAX_EASIZE, NULL, -1, 9), ERROR_INVALID_LEVEL);
    check("a shutdown", DosShutdown(0), ERROR_INVALID_FUNCTION);
    check("a path that is no memory", DosDelete((PSZ)0), ERROR_INVALID_PARAMETER);
}

/* `standin`: drive C holds a file whose name no codepage 437 program can
   write, made by the integration test. */
static int stand_in(void)
{
    char name[CCHMAXPATHCOMP];
    strcpy(name, first("__2026*.TXT"));
    printf("file_rules_test: seen as %s\n", name);
    check("a stand-in opens the file", holds(name, "report"), 1);
    check("-> and deletes it", DosDelete((PSZ)name), NO_ERROR);
    check("-> once", DosDelete((PSZ)name), ERROR_FILE_NOT_FOUND);
    printf("file_rules_test: done %d/%d\n", passed, total);
    return passed == total ? 0 : 1;
}

int main(int argc, char **argv)
{
    HFILE hf;
    PTIB ptib;
    PPIB ppib;
    char *args;
    DosGetInfoBlocks(&ptib, &ppib);
    /* The arguments follow the program's name and its NUL. */
    args = ppib->pib_pchcmd + strlen(ppib->pib_pchcmd) + 1;
    if (strncmp(args, "child ", 6) == 0) return (int)child(args[6], args + 8);
    DosQueryModuleName(ppib->pib_hmte, sizeof program, program);
    if (strncmp(args, "standin", 7) == 0) return stand_in();
    sharing();
    opening();
    inheriting();
    copying();
    naming();
    describing();
    open_full(NAME, 0, FILE_NORMAL, MAKE, RW, NULL, &hf);
    pointer_and_size(hf);
    locks(hf);
    states(hf);
    DosClose(hf);
    DosDelete((PSZ)NAME);
    printf("file_rules_test: done %d/%d\n", passed, total);
    return passed == total ? 0 : 1;
    (void)argc; (void)argv;
}
