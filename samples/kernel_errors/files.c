/* SPDX-License-Identifier: GPL-3.0-or-later */
/* files.c - the errors of the calls on files, folders and their names. */
#include <string.h>
#include "kernel_errors.h"

#define FILE_A   "ERRORS.DAT"
#define FILE_B   "ERRORS2.DAT"
#define NO_FILE  "ERRORS.NOT"
#define FOLDER   "ERRORS.DIR"
#define NOWHERE  "ERRORS.NOT\\X"
#define NO_NAME  "ERR|ORS"
#define NO_DRIVE "Q:\\X"
#define DRIVE_Q  17

#define MAKE     (OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS)
#define EXISTING OPEN_ACTION_OPEN_IF_EXISTS
#define RW       (OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE)
#define READING  (OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE)
#define WRITING  (OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE)

#define NOBODYS_HANDLE   777
#define NOBODYS_SEARCH   999
#define NO_LEVEL         99

/* A name of 255 bytes, one more than a name may have. */
static char too_long[260];

static struct { ULONG cbList, oNext; BYTE fEA, cbName; USHORT cbValue; char text[24]; } fea;
static struct { ULONG cbList, oNext; BYTE cbName; char name[23]; } gea;
static EAOP2 eaop;

/* The attribute `name` with the value "v", to set and to ask for. */
static PEAOP2 one_ea(const char *name)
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

/* Lists whose lengths do not fit their entries. */
static PEAOP2 broken_ea(void)
{
    one_ea("AB");
    fea.cbList -= 2;
    gea.cbList -= 2;
    return &eaop;
}

static APIRET open_all(const char *name, ULONG size, ULONG flags, ULONG mode, PEAOP2 eas, PHFILE hf)
{
    ULONG action;
    return DosOpen((PSZ)name, hf, &action, size, FILE_NORMAL, flags, mode, eas);
}

static APIRET opened(const char *name, ULONG flags, ULONG mode, PHFILE hf) { return open_all(name, 0, flags, mode, NULL, hf); }

static APIRET make(const char *name)
{
    HFILE hf;
    APIRET rc = opened(name, MAKE, RW, &hf);
    if (rc == NO_ERROR) DosClose(hf);
    return rc;
}

APIRET other_program(char op, const char *name)
{
    FILESTATUS3 st;
    ULONG n = 1, list[16];
    memset(&st, 0, sizeof st);
    switch (op) {
    case 'q': return DosQueryPathInfo((PSZ)name, FIL_STANDARD, &st, sizeof st);
    case 's': return DosSetPathInfo((PSZ)name, FIL_STANDARD, &st, sizeof st, 0);
    case 'e': return DosEnumAttribute(ENUMEA_REFTYPE_PATH, (PVOID)name, 1, list, sizeof list, &n, ENUMEA_LEVEL_NO_VALUE);
    }
    return 999;
}

static void opening(void)
{
    HFILE hf, all[64];
    HPIPE pipe;
    ULONG action, n = 0, lock = 0;
    APIRET rc = NO_ERROR;

    E(DosOpen, ERROR_FILE_NOT_FOUND, "a file that is not there", opened(NO_FILE, EXISTING, RW, &hf));
    E(DosOpen, ERROR_PATH_NOT_FOUND, "a folder that is not there", opened(NOWHERE, MAKE, RW, &hf));
    E(DosOpen, ERROR_PATH_NOT_FOUND, "a drive that is not there", opened(NO_DRIVE, MAKE, RW, &hf));
    E(DosOpen, ERROR_ACCESS_DENIED, "a folder", opened(FOLDER, EXISTING, RW, &hf));
    E(DosOpen, ERROR_INVALID_ACCESS, "no such access mode", opened(FILE_A, EXISTING, 3 | OPEN_SHARE_DENYNONE, &hf));
    E(DosOpen, ERROR_INVALID_PARAMETER, "no sharing mode", opened(FILE_A, EXISTING, OPEN_ACCESS_READWRITE, &hf));
    E(DosOpen, ERROR_OPEN_FAILED, "a file that is there, to be made", opened(FILE_A, OPEN_ACTION_CREATE_IF_NEW, RW, &hf));
    E(DosOpen, ERROR_FILENAME_EXCED_RANGE, "a name of 255 bytes", opened(too_long, MAKE, RW, &hf));
    E(DosOpen, ERROR_INVALID_NAME, "a sign no name has", opened(NO_NAME, MAKE, RW, &hf));
    E(DosOpen, ERROR_INVALID_EA_NAME, "an attribute's name with such a sign", open_all(NO_FILE, 0, MAKE, RW, one_ea("A*B"), &hf));
    E(DosOpen, ERROR_EA_LIST_INCONSISTENT, "a list cut short", open_all(NO_FILE, 0, MAKE, RW, broken_ea(), &hf));
    needs("a file for this program only", opened(FILE_A, EXISTING, OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYREADWRITE, &hf));
    E(DosOpen, ERROR_SHARING_VIOLATION, "a file another opener keeps for itself", opened(FILE_A, EXISTING, READING, &all[0]));
    DosClose(hf);
    needs("a pipe of one instance", DosCreateNPipe((PSZ)"\\PIPE\\ERRORS1", &pipe, NP_ACCESS_DUPLEX, 1, 512, 512, 0));
    DosSetNPHState(pipe, NP_NOWAIT);
    DosConnectNPipe(pipe);
    needs("its other end", opened("\\PIPE\\ERRORS1", EXISTING, RW, &hf));
    E(DosOpen, ERROR_PIPE_BUSY, "a pipe whose instances are all in use", opened("\\PIPE\\ERRORS1", EXISTING, RW, &all[0]));
    DosClose(hf);
    DosClose(pipe);
    E(DosOpenL, ERROR_DISK_FULL, "a size the disk has no room for",
      DosOpenL((PSZ)NO_FILE, &hf, &action, 1LL << 60, FILE_NORMAL, MAKE, RW, NULL));
    E(DosProtectOpen, ERROR_FILE_NOT_FOUND, "a file that is not there",
      DosProtectOpen((PSZ)NO_FILE, &hf, &action, 0, FILE_NORMAL, EXISTING, RW, NULL, &lock));
    E(DosProtectOpenL, ERROR_FILE_NOT_FOUND, "a file that is not there",
      DosProtectOpenL((PSZ)NO_FILE, &hf, &action, 0, FILE_NORMAL, EXISTING, RW, NULL, &lock));

    E(DosSetMaxFH, ERROR_INVALID_PARAMETER, "fewer than there are", DosSetMaxFH(1));
    needs("a limit of handles", DosSetMaxFH(30));
    while (n < 64 && (rc = opened(FILE_A, EXISTING, READING, &all[n])) == NO_ERROR) n++;
    E(DosOpen, ERROR_TOO_MANY_OPEN_FILES, "one more than the program may have", rc);
    hf = -1;
    E(DosDupHandle, ERROR_TOO_MANY_OPEN_FILES, "one more than the program may have", n ? DosDupHandle(all[0], &hf) : 999);
    while (n) DosClose(all[--n]);
    needs("more handles", DosSetMaxFH(60));
}

static HFILE waiting_handle;
static volatile APIRET waited;
static FILELOCK half = { 0, 2 };

static VOID APIENTRY wait_for_lock(ULONG_PTR unused)
{
    FILELOCK none = { 0, 0 };
    waited = DosSetFileLocks(waiting_handle, &none, &half, 20000, 0);
    (void)unused;
}

static void locking(HFILE hf, HFILE second)
{
    FILELOCK none = { 0, 0 }, whole = { 0, 4 };
    FILELOCKL wide = { 0, 4 };
    HFILE again;
    LISTIO io;
    LISTIOL iol;
    ULONG n, tries = 0;
    TID tid;
    char buf[4];

    E(DosSetFileLocks, ERROR_INVALID_HANDLE, "a handle that is not open", DosSetFileLocks(NOBODYS_HANDLE, &none, &whole, 0, 0));
    E(DosSetFileLocks, ERROR_INVALID_PARAMETER, "a reserved flag", DosSetFileLocks(hf, &none, &whole, 0, 4));
    E(DosCancelLockRequest, ERROR_INVALID_HANDLE, "a handle that is not open", DosCancelLockRequest(NOBODYS_HANDLE, &whole));
    E(DosCancelLockRequest, ERROR_INVALID_PARAMETER, "no range", DosCancelLockRequest(hf, NULL));
    E(DosCancelLockRequest, ERROR_CANCEL_VIOLATION, "a range nobody waits for", DosCancelLockRequest(hf, &whole));
    E(DosSetFileLocksL, ERROR_INVALID_HANDLE, "a handle that is not open", DosSetFileLocksL(NOBODYS_HANDLE, NULL, &wide, 0, 0));
    E(DosCancelLockRequestL, ERROR_CANCEL_VIOLATION, "a range nobody waits for", DosCancelLockRequestL(hf, &wide));
    needs("a lock", DosSetFileLocks(hf, &none, &whole, 0, 0));
    E(DosSetFileLocks, ERROR_LOCK_VIOLATION, "a range another handle has", DosSetFileLocks(second, &none, &half, 0, 0));
    E(DosRead, ERROR_LOCK_VIOLATION, "a range another handle has", DosRead(second, buf, 1, &n));
    E(DosWrite, ERROR_LOCK_VIOLATION, "a range another handle has", DosWrite(second, "x", 1, &n));
    E(DosSetFileSize, ERROR_LOCK_VIOLATION, "a range another handle has cut off", DosSetFileSize(second, 2));
    E(DosOpen, ERROR_LOCK_VIOLATION, "a file another handle has locked, to be replaced", opened(FILE_A, MAKE, RW, &again));
    E(DosCopy, ERROR_LOCK_VIOLATION, "a file another handle has locked", DosCopy((PSZ)FILE_A, (PSZ)NO_FILE, 0));
    memset(&io, 0, sizeof io);
    io.hFile = second;
    io.CmdFlag = LISTIO_READ;
    io.pBuffer = buf;
    io.NumBytes = 1;
    E(DosListIO, ERROR_LOCK_VIOLATION, "a range another handle has", DosListIO(LISTIO_ORDERED, 1, &io));
    waiting_handle = second;
    waited = 9999;
    needs("a thread", DosCreateThread(&tid, wait_for_lock, 0, 0, 65536));
    while (DosCancelLockRequest(second, &half) != NO_ERROR && tries++ < 500) DosSleep(10);
    DosWaitThread(&tid, DCWW_WAIT);
    E(DosSetFileLocks, ERROR_INTERRUPT, "a wait another thread cancelled", waited);
    DosSetFileLocks(hf, &whole, &none, 0, 0);

    io.hFile = NOBODYS_HANDLE;
    E(DosListIO, ERROR_INVALID_HANDLE, "a handle that is not open", DosListIO(LISTIO_ORDERED, 1, &io));
    io.hFile = hf;
    E(DosListIO, ERROR_INVALID_PARAMETER, "no such mode", DosListIO(NO_LEVEL, 1, &io));
    io.CmdFlag = LISTIO_READ | FILE_CURRENT;
    io.Offset = -1000;
    E(DosListIO, ERROR_NEGATIVE_SEEK, "an entry before the start", DosListIO(LISTIO_ORDERED, 1, &io));
    io.CmdFlag = LISTIO_READ | 3;
    E(DosListIO, ERROR_INVALID_FUNCTION, "an entry from nowhere", DosListIO(LISTIO_ORDERED, 1, &io));
    memset(&iol, 0, sizeof iol);
    iol.hFile = NOBODYS_HANDLE;
    iol.CmdFlag = LISTIO_READ;
    iol.pBuffer = buf;
    iol.NumBytes = 1;
    E(DosListIOL, ERROR_INVALID_HANDLE, "a handle that is not open", DosListIOL(LISTIO_ORDERED, 1, &iol));
}

static void moving_about(HFILE hf, HFILE reader)
{
    LONGLONG wide;
    ULONG at;
    HPIPE rp, wp;

    E(DosSetFilePtr, ERROR_INVALID_FUNCTION, "no such method", DosSetFilePtr(hf, 0, 3, &at));
    E(DosSetFilePtr, ERROR_INVALID_HANDLE, "a handle that is not open", DosSetFilePtr(NOBODYS_HANDLE, 0, FILE_BEGIN, &at));
    E(DosSetFilePtr, ERROR_NEGATIVE_SEEK, "before the start", DosSetFilePtr(hf, -1, FILE_BEGIN, &at));
    needs("a pipe", DosCreatePipe(&rp, &wp, 512));
    E(DosSetFilePtr, ERROR_SEEK_ON_DEVICE, "a pipe", DosSetFilePtr(rp, 0, FILE_BEGIN, &at));
    DosClose(rp);
    DosClose(wp);
    E(DosSetFilePtrL, ERROR_NEGATIVE_SEEK, "before the start", DosSetFilePtrL(hf, -1, FILE_BEGIN, &wide));
    E(DosSetFileSize, ERROR_ACCESS_DENIED, "a handle for reading", DosSetFileSize(reader, 1));
    E(DosSetFileSize, ERROR_INVALID_HANDLE, "a handle that is not open", DosSetFileSize(NOBODYS_HANDLE, 1));
    E(DosSetFileSizeL, ERROR_DISK_FULL, "a size the disk has no room for", DosSetFileSizeL(hf, 1LL << 60));
    E(DosSetFileSizeL, ERROR_INVALID_PARAMETER, "a size below 0", DosSetFileSizeL(hf, -1));
}

static void reading_and_writing(HFILE reader, HFILE writer)
{
    HPIPE rp, wp, server;
    HFILE client;
    LISTIO io;
    ULONG n, tries = 0;
    char buf[4];

    E(DosRead, ERROR_ACCESS_DENIED, "a handle for writing", DosRead(writer, buf, 1, &n));
    E(DosRead, ERROR_INVALID_HANDLE, "a handle that is not open", DosRead(NOBODYS_HANDLE, buf, 1, &n));
    E(DosWrite, ERROR_ACCESS_DENIED, "a handle for reading", DosWrite(reader, "x", 1, &n));
    E(DosWrite, ERROR_INVALID_HANDLE, "a handle that is not open", DosWrite(NOBODYS_HANDLE, "x", 1, &n));
    memset(&io, 0, sizeof io);
    io.hFile = reader;
    io.CmdFlag = LISTIO_WRITE;
    io.pBuffer = buf;
    io.NumBytes = 1;
    E(DosListIO, ERROR_ACCESS_DENIED, "a handle for reading", DosListIO(LISTIO_ORDERED, 1, &io));
    needs("a pipe", DosCreatePipe(&rp, &wp, 512));
    DosClose(rp);
    E(DosWrite, ERROR_BROKEN_PIPE, "a pipe nobody reads", DosWrite(wp, "x", 1, &n));
    E(DosWrite, ERROR_INVALID_PARAMETER, "a buffer that is no memory", DosWrite(writer, NULL, 1, &n));
    io.hFile = wp;
    E(DosListIO, ERROR_SEEK_ON_DEVICE, "an entry for a pipe", DosListIO(LISTIO_ORDERED, 1, &io));
    DosClose(wp);

    needs("a pipe of messages", DosCreateNPipe((PSZ)"\\PIPE\\ERRORS2", &server, NP_ACCESS_DUPLEX,
                                               NP_TYPE_MESSAGE | NP_READMODE_MESSAGE | NP_NOWAIT | 1, 512, 512, 0));
    E(DosRead, ERROR_PIPE_NOT_CONNECTED, "a named pipe nobody has opened", DosRead(server, buf, 1, &n));
    E(DosWrite, ERROR_PIPE_NOT_CONNECTED, "a named pipe nobody has opened", DosWrite(server, "x", 1, &n));
    DosConnectNPipe(server);
    needs("its other end", opened("\\PIPE\\ERRORS2", EXISTING, RW, &client));
    while (DosConnectNPipe(server) == ERROR_PIPE_NOT_CONNECTED && tries++ < 500) DosSleep(10);
    E(DosRead, ERROR_NO_DATA, "an empty pipe that does not wait", DosRead(server, buf, 1, &n));
    needs("a message", DosWrite(client, "message", 7, &n));
    E(DosRead, ERROR_MORE_DATA, "a message longer than the buffer", DosRead(server, buf, 2, &n));
    DosClose(client);
    DosClose(server);
}

static void handles(HFILE hf)
{
    ULONG type, attr, state;
    HFILE copy = NOBODYS_HANDLE, none = -1;

    E(DosQueryHType, ERROR_INVALID_HANDLE, "a handle that is not open", DosQueryHType(NOBODYS_HANDLE, &type, &attr));
    E(DosQueryFHState, ERROR_INVALID_HANDLE, "a handle that is not open", DosQueryFHState(NOBODYS_HANDLE, &state));
    E(DosSetFHState, ERROR_INVALID_HANDLE, "a handle that is not open", DosSetFHState(NOBODYS_HANDLE, 0));
    E(DosSetFHState, ERROR_INVALID_PARAMETER, "the access mode", DosSetFHState(hf, OPEN_ACCESS_READWRITE));
    E(DosDupHandle, ERROR_INVALID_HANDLE, "a handle that is not open", DosDupHandle(NOBODYS_HANDLE, &none));
    E(DosDupHandle, ERROR_INVALID_TARGET_HANDLE, "onto a number that is no handle", DosDupHandle(hf, &copy));
    E(DosResetBuffer, ERROR_INVALID_HANDLE, "a handle that is not open", DosResetBuffer(NOBODYS_HANDLE));
    E(DosClose, ERROR_INVALID_HANDLE, "a handle that is not open", DosClose(NOBODYS_HANDLE));
    E(DosDevIOCtl, ERROR_INVALID_HANDLE, "a handle that is not open", DosDevIOCtl(NOBODYS_HANDLE, 1, 1, NULL, 0, NULL, NULL, 0, NULL));
    E(DosDevIOCtl, ERROR_INVALID_FUNCTION, "any function", DosDevIOCtl(hf, 1, 1, NULL, 0, NULL, NULL, 0, NULL));
}

/* A protected handle takes no call that does not give its lock. */
static void protected_handle(void)
{
    static ULONG list[16];
    FILESTATUS3 st;
    FILELOCK range = { 0, 1 };
    FILELOCKL wide = { 0, 1 };
    LONGLONG where;
    HFILE hf;
    ULONG action, lock = 0, wrong, n = 1, state;
    char buf[4];

    needs("a protected handle", DosProtectOpen((PSZ)FILE_A, &hf, &action, 0, FILE_NORMAL, EXISTING,
                                               RW | OPEN_FLAGS_PROTECTED_HANDLE, NULL, &lock));
    wrong = lock + 1;
    memset(&st, 0, sizeof st);
    E(DosClose, ERROR_ACCESS_DENIED, "a protected handle", DosClose(hf));
    E(DosProtectClose, ERROR_ACCESS_DENIED, "a wrong lock", DosProtectClose(hf, wrong));
    where = -1;
    E(DosDupHandle, ERROR_ACCESS_DENIED, "a protected handle", DosDupHandle(hf, (PHFILE)&where));
    E(DosCancelLockRequest, ERROR_ACCESS_DENIED, "a protected handle", DosCancelLockRequest(hf, &range));
    E(DosProtectRead, ERROR_ACCESS_DENIED, "a wrong lock", DosProtectRead(hf, buf, 1, &n, wrong));
    E(DosProtectWrite, ERROR_ACCESS_DENIED, "a wrong lock", DosProtectWrite(hf, "x", 1, &n, wrong));
    E(DosProtectSetFilePtr, ERROR_ACCESS_DENIED, "a wrong lock", DosProtectSetFilePtr(hf, 0, FILE_BEGIN, &n, wrong));
    E(DosProtectSetFilePtrL, ERROR_ACCESS_DENIED, "a wrong lock", DosProtectSetFilePtrL(hf, 0, FILE_BEGIN, &where, wrong));
    E(DosProtectSetFileSize, ERROR_ACCESS_DENIED, "a wrong lock", DosProtectSetFileSize(hf, 1, wrong));
    E(DosProtectSetFileSizeL, ERROR_ACCESS_DENIED, "a wrong lock", DosProtectSetFileSizeL(hf, 1, wrong));
    E(DosProtectSetFileLocks, ERROR_ACCESS_DENIED, "a wrong lock", DosProtectSetFileLocks(hf, NULL, &range, 0, 0, wrong));
    E(DosProtectSetFileLocksL, ERROR_ACCESS_DENIED, "a wrong lock", DosProtectSetFileLocksL(hf, NULL, &wide, 0, 0, wrong));
    E(DosProtectQueryFileInfo, ERROR_ACCESS_DENIED, "a wrong lock", DosProtectQueryFileInfo(hf, FIL_STANDARD, (PCHAR)&st, sizeof st, wrong));
    E(DosProtectSetFileInfo, ERROR_ACCESS_DENIED, "a wrong lock", DosProtectSetFileInfo(hf, FIL_STANDARD, (PCHAR)&st, sizeof st, wrong));
    E(DosProtectQueryFHState, ERROR_ACCESS_DENIED, "a wrong lock", DosProtectQueryFHState(hf, &state, wrong));
    E(DosProtectSetFHState, ERROR_ACCESS_DENIED, "a wrong lock", DosProtectSetFHState(hf, 0, wrong));
    n = 1;
    E(DosProtectEnumAttribute, ERROR_ACCESS_DENIED, "a wrong lock",
      DosProtectEnumAttribute(ENUMEA_REFTYPE_FHANDLE, &hf, 1, list, sizeof list, &n, ENUMEA_LEVEL_NO_VALUE, wrong));
    needs("the lock", DosProtectClose(hf, lock));
}

static void informing(HFILE hf, HFILE reader, HFILE writer)
{
    FILESTATUS3 st;
    HFILE hold;

    needs("a file's information", DosQueryFileInfo(hf, FIL_STANDARD, &st, sizeof st));
    E(DosQueryFileInfo, ERROR_ACCESS_DENIED, "a handle for writing", DosQueryFileInfo(writer, FIL_STANDARD, &st, sizeof st));
    E(DosQueryFileInfo, ERROR_INVALID_HANDLE, "a handle that is not open", DosQueryFileInfo(NOBODYS_HANDLE, FIL_STANDARD, &st, sizeof st));
    E(DosQueryFileInfo, ERROR_BUFFER_OVERFLOW, "a buffer cut short", DosQueryFileInfo(hf, FIL_STANDARD, &st, sizeof st - 1));
    E(DosQueryFileInfo, ERROR_INVALID_LEVEL, "no such level", DosQueryFileInfo(hf, NO_LEVEL, &st, sizeof st));
    E(DosQueryFileInfo, ERROR_INVALID_EA_NAME, "an attribute no file has", DosQueryFileInfo(hf, FIL_QUERYEASFROMLIST, one_ea("A*B"), sizeof eaop));
    E(DosQueryFileInfo, ERROR_EA_LIST_INCONSISTENT, "a list cut short", DosQueryFileInfo(hf, FIL_QUERYEASFROMLIST, broken_ea(), sizeof eaop));
    E(DosSetFileInfo, ERROR_ACCESS_DENIED, "a handle for reading", DosSetFileInfo(reader, FIL_STANDARD, &st, sizeof st));
    E(DosSetFileInfo, ERROR_INVALID_HANDLE, "a handle that is not open", DosSetFileInfo(NOBODYS_HANDLE, FIL_STANDARD, &st, sizeof st));
    E(DosSetFileInfo, ERROR_INSUFFICIENT_BUFFER, "a buffer cut short", DosSetFileInfo(hf, FIL_STANDARD, &st, sizeof st - 1));
    E(DosSetFileInfo, ERROR_INVALID_LEVEL, "no such level", DosSetFileInfo(hf, NO_LEVEL, &st, sizeof st));
    E(DosSetFileInfo, ERROR_INVALID_EA_NAME, "an attribute no file has", DosSetFileInfo(hf, FIL_QUERYEASIZE, one_ea("A*B"), sizeof eaop));
    E(DosSetFileInfo, ERROR_EA_LIST_INCONSISTENT, "a list cut short", DosSetFileInfo(hf, FIL_QUERYEASIZE, broken_ea(), sizeof eaop));

    E(DosQueryPathInfo, ERROR_FILE_NOT_FOUND, "a file that is not there", DosQueryPathInfo((PSZ)NO_FILE, FIL_STANDARD, &st, sizeof st));
    E(DosQueryPathInfo, ERROR_PATH_NOT_FOUND, "a folder that is not there", DosQueryPathInfo((PSZ)NOWHERE, FIL_STANDARD, &st, sizeof st));
    E(DosQueryPathInfo, ERROR_BUFFER_OVERFLOW, "a buffer cut short", DosQueryPathInfo((PSZ)FILE_A, FIL_STANDARD, &st, sizeof st - 1));
    E(DosQueryPathInfo, ERROR_INVALID_LEVEL, "no such level", DosQueryPathInfo((PSZ)FILE_A, NO_LEVEL, &st, sizeof st));
    E(DosQueryPathInfo, ERROR_FILENAME_EXCED_RANGE, "a name of 255 bytes", DosQueryPathInfo((PSZ)too_long, FIL_STANDARD, &st, sizeof st));
    E(DosQueryPathInfo, ERROR_INVALID_NAME, "a sign no name has", DosQueryPathInfo((PSZ)NO_NAME, FIL_STANDARD, &st, sizeof st));
    E(DosQueryPathInfo, ERROR_INVALID_EA_NAME, "an attribute no file has", DosQueryPathInfo((PSZ)FILE_A, FIL_QUERYEASFROMLIST, one_ea("A*B"), sizeof eaop));
    E(DosQueryPathInfo, ERROR_EA_LIST_INCONSISTENT, "a list cut short", DosQueryPathInfo((PSZ)FILE_A, FIL_QUERYEASFROMLIST, broken_ea(), sizeof eaop));
    needs("a file's information", DosQueryPathInfo((PSZ)FILE_A, FIL_STANDARD, &st, sizeof st));
    E(DosSetPathInfo, ERROR_FILE_NOT_FOUND, "a file that is not there", DosSetPathInfo((PSZ)NO_FILE, FIL_STANDARD, &st, sizeof st, 0));
    E(DosSetFileMode, ERROR_FILE_NOT_FOUND, "a file that is not there", DosSetFileMode((PSZ)NO_FILE, FILE_NORMAL, 0));
    E(DosSetPathInfo, ERROR_PATH_NOT_FOUND, "a folder that is not there", DosSetPathInfo((PSZ)NOWHERE, FIL_STANDARD, &st, sizeof st, 0));
    E(DosSetPathInfo, ERROR_INVALID_PARAMETER, "a reserved option", DosSetPathInfo((PSZ)FILE_A, FIL_STANDARD, &st, sizeof st, 1));
    E(DosSetPathInfo, ERROR_INVALID_LEVEL, "no such level", DosSetPathInfo((PSZ)FILE_A, NO_LEVEL, &st, sizeof st, 0));
    E(DosSetPathInfo, ERROR_FILENAME_EXCED_RANGE, "a name of 255 bytes", DosSetPathInfo((PSZ)too_long, FIL_STANDARD, &st, sizeof st, 0));
    E(DosSetPathInfo, ERROR_INVALID_NAME, "a sign no name has", DosSetPathInfo((PSZ)NO_NAME, FIL_STANDARD, &st, sizeof st, 0));
    E(DosSetPathInfo, ERROR_INSUFFICIENT_BUFFER, "a buffer cut short", DosSetPathInfo((PSZ)FILE_A, FIL_STANDARD, &st, sizeof st - 1, 0));
    E(DosSetPathInfo, ERROR_INVALID_EA_NAME, "an attribute no file has", DosSetPathInfo((PSZ)FILE_A, FIL_QUERYEASIZE, one_ea("A*B"), sizeof eaop, 0));
    E(DosSetPathInfo, ERROR_EA_LIST_INCONSISTENT, "a list cut short", DosSetPathInfo((PSZ)FILE_A, FIL_QUERYEASIZE, broken_ea(), sizeof eaop, 0));
    st.fdateLastWrite.month = 13;
    E(DosSetFileInfo, ERROR_INVALID_PARAMETER, "a month 13", DosSetFileInfo(hf, FIL_STANDARD, &st, sizeof st));

    needs("a file for this program only", opened(FILE_B, MAKE, OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYREADWRITE | OPEN_FLAGS_NOINHERIT, &hold));
    E(DosQueryPathInfo, ERROR_SHARING_VIOLATION, "a file another program keeps for itself", other('q', FILE_B));
    E(DosSetPathInfo, ERROR_SHARING_VIOLATION, "a file another program keeps for itself", other('s', FILE_B));
    E(DosEnumAttribute, ERROR_SHARING_VIOLATION, "a file another program keeps for itself", other('e', FILE_B));
    E(DosDelete, ERROR_SHARING_VIOLATION, "a file that is open", DosDelete((PSZ)FILE_B));
    E(DosForceDelete, ERROR_SHARING_VIOLATION, "a file that is open", DosForceDelete((PSZ)FILE_B));
    E(DosMove, ERROR_SHARING_VIOLATION, "a file that is open", DosMove((PSZ)FILE_B, (PSZ)NO_FILE));
    E(DosCopy, ERROR_SHARING_VIOLATION, "a file that is kept from others", DosCopy((PSZ)FILE_B, (PSZ)NO_FILE, 0));
    DosClose(hold);
}

static APIRET listed(ULONG type, const char *name, ULONG from, ULONG room, ULONG level)
{
    static ULONG buffer[64];
    ULONG n = 1;
    return DosEnumAttribute(type, (PVOID)name, from, buffer, room, &n, level);
}

static void attributes(void)
{
    HFILE none = NOBODYS_HANDLE;
    ULONG n = 1, buffer[8];

    needs("an attribute", DosSetPathInfo((PSZ)FILE_A, FIL_QUERYEASIZE, one_ea("AB"), sizeof eaop, 0));
    E(DosEnumAttribute, ERROR_FILE_NOT_FOUND, "a file that is not there", listed(ENUMEA_REFTYPE_PATH, NO_FILE, 1, 256, 1));
    E(DosEnumAttribute, ERROR_PATH_NOT_FOUND, "a folder that is not there", listed(ENUMEA_REFTYPE_PATH, NOWHERE, 1, 256, 1));
    E(DosEnumAttribute, ERROR_INVALID_HANDLE, "a handle that is not open",
      DosEnumAttribute(ENUMEA_REFTYPE_FHANDLE, &none, 1, buffer, sizeof buffer, &n, 1));
    E(DosEnumAttribute, ERROR_INVALID_PARAMETER, "entry 0", listed(ENUMEA_REFTYPE_PATH, FILE_A, 0, 256, 1));
    E(DosEnumAttribute, ERROR_BUFFER_OVERFLOW, "no room for the first", listed(ENUMEA_REFTYPE_PATH, FILE_A, 1, 4, 1));
    E(DosEnumAttribute, ERROR_INVALID_LEVEL, "no such level", listed(ENUMEA_REFTYPE_PATH, FILE_A, 1, 256, NO_LEVEL));
    E(DosEnumAttribute, ERROR_FILENAME_EXCED_RANGE, "a name of 255 bytes", listed(ENUMEA_REFTYPE_PATH, too_long, 1, 256, 1));
    E(DosEnumAttribute, ERROR_INVALID_NAME, "a sign no name has", listed(ENUMEA_REFTYPE_PATH, NO_NAME, 1, 256, 1));
}

static void searching(void)
{
    static struct { EAOP2 op; ULONG room[128]; } eas;
    static HDIR dirs[1100];
    FILEFINDBUF3 found;
    HDIR dir;
    ULONG one = 1, n = 0;
    APIRET rc = NO_ERROR;
    char small[16], buf[40];
#define FIND(pattern, handle, attr, buffer, size, level) \
    (one = 1, dir = (handle), DosFindFirst((PSZ)(pattern), &dir, (attr), (buffer), (size), &one, (level)))

    E(DosFindFirst, ERROR_PATH_NOT_FOUND, "a folder that is not there", FIND(NOWHERE, HDIR_CREATE, 0, &found, sizeof found, FIL_STANDARD));
    E(DosFindFirst, ERROR_INVALID_HANDLE, "a search that is not there", FIND("*", NOBODYS_SEARCH, 0, &found, sizeof found, FIL_STANDARD));
    E(DosFindFirst, ERROR_NO_MORE_FILES, "nothing by that name", FIND(NO_FILE, HDIR_CREATE, 0, &found, sizeof found, FIL_STANDARD));
    E(DosFindFirst, ERROR_INVALID_PARAMETER, "a reserved attribute", FIND("*", HDIR_CREATE, 0x40, &found, sizeof found, FIL_STANDARD));
    E(DosFindFirst, ERROR_BUFFER_OVERFLOW, "no room for the first", FIND(FILE_A, HDIR_CREATE, 0, small, sizeof small, FIL_STANDARD));
    E(DosFindFirst, ERROR_FILENAME_EXCED_RANGE, "a name of 255 bytes", FIND(too_long, HDIR_CREATE, 0, &found, sizeof found, FIL_STANDARD));
    memset(&eas, 0, sizeof eas);
    eas.op = *one_ea("A*B");
    E(DosFindFirst, ERROR_INVALID_EA_NAME, "an attribute no file has", FIND(FILE_A, HDIR_CREATE, 0, &eas, sizeof eas, FIL_QUERYEASFROMLIST));
    eas.op = *broken_ea();
    E(DosFindFirst, ERROR_EA_LIST_INCONSISTENT, "a list cut short", FIND(FILE_A, HDIR_CREATE, 0, &eas, sizeof eas, FIL_QUERYEASFROMLIST));
    E(DosFindFirst, ERROR_INVALID_LEVEL, "a level there is not", FIND(FILE_A, HDIR_CREATE, 0, &found, sizeof found, NO_LEVEL));
    needs("an attribute", DosSetPathInfo((PSZ)FILE_A, FIL_QUERYEASIZE, one_ea("BIG"), sizeof(EAOP2), 0));
    needs("another", DosSetPathInfo((PSZ)FILE_B, FIL_QUERYEASIZE, one_ea("BIG"), sizeof(EAOP2), 0));
    /* The least room that is enough for the entry without them. */
    for (n = sizeof(EAOP2); n < sizeof eas; n++) {
        eas.op = *one_ea("BIG");
        if ((rc = FIND("ERRORS*.DAT", HDIR_CREATE, 0, &eas, n, FIL_QUERYEASFROMLIST)) != ERROR_BUFFER_OVERFLOW) break;
    }
    E(DosFindFirst, ERROR_EAS_DIDNT_FIT, "room for the first without its attributes", rc);
    eas.op = *one_ea("BIG");
    one = 1;
    E(DosFindNext, ERROR_EAS_DIDNT_FIT, "room for the next without its attributes", DosFindNext(dir, &eas, n + 4, &one));
    DosFindClose(dir);
    n = 0;
    needs("two files", FIND("ERRORS*.DAT", HDIR_CREATE, 0, &found, sizeof found, FIL_STANDARD));
    one = 1;
    E(DosFindNext, ERROR_BUFFER_OVERFLOW, "no room for the next", DosFindNext(dir, small, sizeof small, &one));
    one = 1;
    E(DosFindNext, ERROR_INVALID_PARAMETER, "a buffer that is no memory", DosFindNext(dir, NULL, sizeof found, &one));
    one = 1;
    needs("the second", DosFindNext(dir, &found, sizeof found, &one));
    one = 1;
    E(DosFindNext, ERROR_NO_MORE_FILES, "nothing left", DosFindNext(dir, &found, sizeof found, &one));
    DosFindClose(dir);
    one = 1;
    E(DosFindNext, ERROR_INVALID_HANDLE, "a search that is not there", DosFindNext(NOBODYS_SEARCH, &found, sizeof found, &one));
    E(DosFindClose, ERROR_INVALID_HANDLE, "a search that is not there", DosFindClose(NOBODYS_SEARCH));
    while (n < 1100 && (rc = FIND("*", HDIR_CREATE, 0, &found, sizeof found, FIL_STANDARD)) == NO_ERROR) dirs[n++] = dir;
    E(DosFindFirst, ERROR_NO_MORE_SEARCH_HANDLES, "one search more than there may be", rc);
    while (n) DosFindClose(dirs[--n]);

    E(DosSearchPath, ERROR_FILE_NOT_FOUND, "a file in no folder of the path", DosSearchPath(0, (PSZ)"C:\\", (PSZ)NO_FILE, (PBYTE)buf, sizeof buf));
    E(DosSearchPath, ERROR_INVALID_PARAMETER, "a reserved flag", DosSearchPath(0x100, (PSZ)"C:\\", (PSZ)FILE_A, (PBYTE)buf, sizeof buf));
    E(DosSearchPath, ERROR_BUFFER_OVERFLOW, "no room for the name", DosSearchPath(SEARCH_CUR_DIRECTORY, (PSZ)"C:\\", (PSZ)FILE_A, (PBYTE)buf, 4));
    E(DosSearchPath, ERROR_ENVVAR_NOT_FOUND, "a variable that is not there", DosSearchPath(SEARCH_ENVIRONMENT, (PSZ)"NO_SUCH_VARIABLE", (PSZ)FILE_A, (PBYTE)buf, sizeof buf));
    E(DosEditName, ERROR_INVALID_PARAMETER, "a level there is not", DosEditName(2, (PSZ)"a", (PSZ)"b", (PBYTE)buf, sizeof buf));
    E(DosEditName, ERROR_INVALID_NAME, "a path", DosEditName(1, (PSZ)"A\\B", (PSZ)"*", (PBYTE)buf, sizeof buf));
    E(DosEditName, ERROR_BUFFER_OVERFLOW, "no room for the name", DosEditName(1, (PSZ)"LONGER", (PSZ)"*", (PBYTE)buf, 3));
}

static void folders(void)
{
    char path[CCHMAXPATH];
    ULONG n = 1;

    E(DosCreateDir, ERROR_PATH_NOT_FOUND, "a folder that is not there", DosCreateDir((PSZ)NOWHERE, NULL));
    E(DosCreateDir, ERROR_ACCESS_DENIED, "a name that is there", DosCreateDir((PSZ)FOLDER, NULL));
    E(DosCreateDir, ERROR_FILENAME_EXCED_RANGE, "a name of 255 bytes", DosCreateDir((PSZ)too_long, NULL));
    E(DosCreateDir, ERROR_INVALID_NAME, "a sign no name has", DosCreateDir((PSZ)NO_NAME, NULL));
    one_ea("AB")->fpFEA2List = NULL;
    E(DosCreateDir, ERROR_INVALID_PARAMETER, "attributes without a list", DosCreateDir((PSZ)NO_FILE, &eaop));
    E(DosCreateDir, ERROR_INVALID_EA_NAME, "an attribute no file has", DosCreateDir((PSZ)NO_FILE, one_ea("A*B")));
    E(DosCreateDir, ERROR_EA_LIST_INCONSISTENT, "a list cut short", DosCreateDir((PSZ)NO_FILE, broken_ea()));

    E(DosDeleteDir, ERROR_FILE_NOT_FOUND, "a folder that is not there", DosDeleteDir((PSZ)NO_FILE));
    E(DosDeleteDir, ERROR_PATH_NOT_FOUND, "a folder on the way that is not there", DosDeleteDir((PSZ)NOWHERE));
    E(DosDeleteDir, ERROR_ACCESS_DENIED, "a file", DosDeleteDir((PSZ)FILE_A));
    E(DosDeleteDir, ERROR_FILENAME_EXCED_RANGE, "a name of 255 bytes", DosDeleteDir((PSZ)too_long));
    E(DosDeleteDir, ERROR_INVALID_NAME, "a sign no name has", DosDeleteDir((PSZ)NO_NAME));
    E(DosDeleteDir, ERROR_INVALID_PARAMETER, "no name", DosDeleteDir(NULL));

    E(DosSetCurrentDir, ERROR_PATH_NOT_FOUND, "a folder that is not there", DosSetCurrentDir((PSZ)NO_FILE));
    E(DosSetCurrentDir, ERROR_INVALID_PARAMETER, "no name", DosSetCurrentDir(NULL));
    E(DosSetCurrentDir, ERROR_INVALID_NAME, "a sign no name has", DosSetCurrentDir((PSZ)NO_NAME));
    E(DosSetCurrentDir, ERROR_FILENAME_EXCED_RANGE, "a name of 255 bytes", DosSetCurrentDir((PSZ)too_long));
    needs("the folder for the current one", DosSetCurrentDir((PSZ)FOLDER));
    E(DosDeleteDir, ERROR_CURRENT_DIRECTORY, "the current folder", DosDeleteDir((PSZ)"C:\\" FOLDER));
    E(DosMove, ERROR_DIRECTORY_IN_CDS, "the current folder", DosMove((PSZ)"C:\\" FOLDER, (PSZ)"C:\\" NO_FILE));
    E(DosQueryCurrentDir, ERROR_BUFFER_OVERFLOW, "no room for the name", DosQueryCurrentDir(0, (PBYTE)path, &n));
    DosSetCurrentDir((PSZ)"C:\\");
    n = sizeof path;
    E(DosQueryCurrentDir, ERROR_INVALID_DRIVE, "a drive that is not there", DosQueryCurrentDir(DRIVE_Q, (PBYTE)path, &n));
    E(DosSetDefaultDisk, ERROR_INVALID_DRIVE, "a drive that is not there", DosSetDefaultDisk(DRIVE_Q));
    E(DosSetVerify, ERROR_INVALID_VERIFY_SWITCH, "neither on nor off", DosSetVerify(2));
}

static void copying_and_moving(void)
{
    E(DosDelete, ERROR_FILE_NOT_FOUND, "a file that is not there", DosDelete((PSZ)NO_FILE));
    E(DosDelete, ERROR_PATH_NOT_FOUND, "a folder that is not there", DosDelete((PSZ)NOWHERE));
    E(DosDelete, ERROR_ACCESS_DENIED, "a folder", DosDelete((PSZ)FOLDER));
    E(DosDelete, ERROR_INVALID_PARAMETER, "no name", DosDelete(NULL));
    E(DosDelete, ERROR_FILENAME_EXCED_RANGE, "a name of 255 bytes", DosDelete((PSZ)too_long));
    E(DosDelete, ERROR_INVALID_NAME, "a sign no name has", DosDelete((PSZ)NO_NAME));
    E(DosForceDelete, ERROR_FILE_NOT_FOUND, "a file that is not there", DosForceDelete((PSZ)NO_FILE));
    E(DosForceDelete, ERROR_PATH_NOT_FOUND, "a folder that is not there", DosForceDelete((PSZ)NOWHERE));
    E(DosForceDelete, ERROR_ACCESS_DENIED, "a folder", DosForceDelete((PSZ)FOLDER));
    E(DosForceDelete, ERROR_INVALID_PARAMETER, "no name", DosForceDelete(NULL));
    E(DosForceDelete, ERROR_FILENAME_EXCED_RANGE, "a name of 255 bytes", DosForceDelete((PSZ)too_long));
    E(DosForceDelete, ERROR_INVALID_NAME, "a sign no name has", DosForceDelete((PSZ)NO_NAME));

    E(DosMove, ERROR_FILE_NOT_FOUND, "a file that is not there", DosMove((PSZ)NO_FILE, (PSZ)"X"));
    E(DosMove, ERROR_PATH_NOT_FOUND, "into a folder that is not there", DosMove((PSZ)FILE_A, (PSZ)NOWHERE));
    E(DosMove, ERROR_ACCESS_DENIED, "onto a file that is there", DosMove((PSZ)FILE_A, (PSZ)FILE_B));
    E(DosMove, ERROR_INVALID_PARAMETER, "no name", DosMove((PSZ)FILE_A, NULL));
    E(DosMove, ERROR_FILENAME_EXCED_RANGE, "a name of 255 bytes", DosMove((PSZ)FILE_A, (PSZ)too_long));
    E(DosMove, ERROR_INVALID_NAME, "a sign no name has", DosMove((PSZ)FILE_A, (PSZ)NO_NAME));
    E(DosMove, ERROR_CIRCULARITY_REQUESTED, "a folder into itself", DosMove((PSZ)FOLDER, (PSZ)FOLDER "\\IN"));

    E(DosCopy, ERROR_FILE_NOT_FOUND, "a file that is not there", DosCopy((PSZ)NO_FILE, (PSZ)"X", 0));
    E(DosCopy, ERROR_PATH_NOT_FOUND, "into a folder that is not there", DosCopy((PSZ)FILE_A, (PSZ)NOWHERE, 0));
    E(DosCopy, ERROR_ACCESS_DENIED, "onto a file that is there", DosCopy((PSZ)FILE_A, (PSZ)FILE_B, 0));
    E(DosCopy, ERROR_INVALID_PARAMETER, "a reserved option", DosCopy((PSZ)FILE_A, (PSZ)NO_FILE, 8));
    E(DosCopy, ERROR_FILENAME_EXCED_RANGE, "a name of 255 bytes", DosCopy((PSZ)FILE_A, (PSZ)too_long, 0));
    E(DosCopy, ERROR_INVALID_NAME, "a sign no name has", DosCopy((PSZ)FILE_A, (PSZ)NO_NAME, 0));
    E(DosCopy, ERROR_DIRECTORY, "a folder onto a file", DosCopy((PSZ)FOLDER, (PSZ)FILE_A, DCPY_EXISTING));
}

static void drives(void)
{
    static struct { BYTE length; char text[31]; } label;
    BYTE info[64];
    ULONG n = 0;
#define CTL(function, route, handle, method) (n = sizeof info, DosFSCtl(info, sizeof info, &n, NULL, 0, NULL, (function), (PSZ)(route), (handle), (method)))

    E(DosQueryFSInfo, ERROR_INVALID_DRIVE, "a drive that is not there", DosQueryFSInfo(DRIVE_Q, FSIL_ALLOC, info, sizeof info));
    E(DosQueryFSInfo, ERROR_BUFFER_OVERFLOW, "a buffer cut short", DosQueryFSInfo(0, FSIL_ALLOC, info, 4));
    E(DosQueryFSInfo, ERROR_INVALID_LEVEL, "no such level", DosQueryFSInfo(0, NO_LEVEL, info, sizeof info));
    label.length = 3;
    strcpy(label.text, "NEW");
    E(DosSetFSInfo, ERROR_INVALID_DRIVE, "a drive that is not there", DosSetFSInfo(DRIVE_Q, FSIL_VOLSER, &label, 5));
    E(DosSetFSInfo, ERROR_INSUFFICIENT_BUFFER, "a label cut short", DosSetFSInfo(0, FSIL_VOLSER, &label, 2));
    E(DosSetFSInfo, ERROR_INVALID_LEVEL, "no such level", DosSetFSInfo(0, NO_LEVEL, &label, 5));
    strcpy(label.text, "N*W");
    E(DosSetFSInfo, ERROR_INVALID_NAME, "a sign no label has", DosSetFSInfo(0, FSIL_VOLSER, &label, 5));
    label.length = 12;
    strcpy(label.text, "TWELVE_SIGNS");
    E(DosSetFSInfo, ERROR_LABEL_TOO_LONG, "a label of 12 bytes", DosSetFSInfo(0, FSIL_VOLSER, &label, 14));
    n = sizeof info;
    E(DosQueryFSAttach, ERROR_INVALID_DRIVE, "a drive that is not there", DosQueryFSAttach((PSZ)"Q:", 0, FSAIL_QUERYNAME, (PFSQBUFFER2)info, &n));
    n = 4;
    E(DosQueryFSAttach, ERROR_BUFFER_OVERFLOW, "a buffer cut short", DosQueryFSAttach((PSZ)"C:", 0, FSAIL_QUERYNAME, (PFSQBUFFER2)info, &n));
    n = sizeof info;
    E(DosQueryFSAttach, ERROR_INVALID_LEVEL, "no such level", DosQueryFSAttach((PSZ)"C:", 0, NO_LEVEL, (PFSQBUFFER2)info, &n));
    n = sizeof info;
    E(DosQueryFSAttach, ERROR_NO_MORE_ITEMS, "a drive past the last", DosQueryFSAttach(NULL, 99, FSAIL_DRVNUMBER, (PFSQBUFFER2)info, &n));

    E(DosFSCtl, ERROR_INVALID_FUNCTION, "another function", CTL(1, "C:", -1, FSCTL_PATHNAME));
    E(DosFSCtl, ERROR_INVALID_HANDLE, "a handle that is not open", CTL(FSCTL_MAX_EASIZE, NULL, NOBODYS_HANDLE, FSCTL_HANDLE));
    E(DosFSCtl, ERROR_INVALID_PARAMETER, "a handle and a path", CTL(FSCTL_MAX_EASIZE, "C:", 1, FSCTL_PATHNAME));
    E(DosFSCtl, ERROR_INVALID_LEVEL, "no such method", CTL(FSCTL_MAX_EASIZE, NULL, -1, NO_LEVEL));
    E(DosFSCtl, ERROR_INVALID_FSD_NAME, "a file system that is not there", CTL(FSCTL_MAX_EASIZE, "NOFS", -1, FSCTL_FSDNAME));
    E(DosFSCtl, ERROR_BUFFER_OVERFLOW, "a buffer cut short",
      DosFSCtl(info, 4, &n, NULL, 0, NULL, FSCTL_MAX_EASIZE, (PSZ)"C:", -1, FSCTL_PATHNAME));
    E(DosFSCtl, ERROR_PATH_NOT_FOUND, "a drive that is not there", CTL(FSCTL_MAX_EASIZE, NO_DRIVE, -1, FSCTL_PATHNAME));
    E(DosFSCtl, ERROR_FILENAME_EXCED_RANGE, "a name of 255 bytes", CTL(FSCTL_MAX_EASIZE, too_long, -1, FSCTL_PATHNAME));
}

void files(void)
{
    HFILE hf, second, reader, writer;
    ULONG n;

    memset(too_long, 'N', 255);
    needs("a file", make(FILE_A));
    needs("another file", make(FILE_B));
    needs("a folder", DosCreateDir((PSZ)FOLDER, NULL));
    opening();
    needs("the file", opened(FILE_A, EXISTING, RW, &hf));
    needs("the file again", opened(FILE_A, EXISTING, RW, &second));
    needs("the file to read", opened(FILE_A, EXISTING, READING, &reader));
    needs("the file to write", opened(FILE_A, EXISTING, WRITING, &writer));
    needs("its content", DosWrite(hf, "0123456789", 10, &n));
    DosSetFilePtr(hf, 0, FILE_BEGIN, &n);
    locking(hf, second);
    moving_about(hf, reader);
    reading_and_writing(reader, writer);
    handles(hf);
    informing(hf, reader, writer);
    DosClose(hf);
    DosClose(second);
    DosClose(reader);
    DosClose(writer);
    protected_handle();
    attributes();
    searching();
    folders();
    copying_and_moving();
    drives();
    DosDelete((PSZ)FILE_A);
    DosDelete((PSZ)FILE_B);
    DosDeleteDir((PSZ)FOLDER);
}
