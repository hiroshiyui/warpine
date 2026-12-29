/* SPDX-License-Identifier: GPL-3.0-or-later */
/* modules.c - the errors of the calls on modules and their resources, with
 * modules this program writes: a header, and nothing in it. */
#include <string.h>
#include "kernel_errors.h"

#define FILE_D    "ERRDLL.DLL"
#define FOLDER    "ERRDLL.DIR"
#define NO_MODULE "ERRNONE"
#define NO_HMOD   ((HMODULE)0x7777)
#define NO_ENTRY  9999
/* The longest value DosSetExtLIBPATH takes. */
#define LONGEST   1024

/* The header at NEW_HEADER, and the fields of it that are written. */
#define SIZE       1024
#define NEW_HEADER 0x80
#define E_LFANEW   0x3C
#define FLAGS      0x10
#define OBJECTS    0x40
#define EXTENSION  0xB0                  /* a WE module's */
#define EXT_AT     0x200
#define EXT_SIZE   0x28

#define LIBRARY     0x00008000UL
#define PROGRAM     0UL
#define LINK_ERRORS 0x00002000UL

#ifdef __x86_64__
#define OURS   "WE"
#define OTHERS "LX"
#else
#define OURS   "LX"
#define OTHERS "WE"
#endif

static BYTE image[SIZE];
static char full[CCHMAXPATH];            /* FILE_D with its drive and folder */
static char long_text[LONGEST + 2];

static void word(ULONG at, ULONG value) { memcpy(image + at, &value, sizeof value); }

/* Writes a module of `signature` and `flags` to FILE_D, its first `bytes`,
 * and loads it. */
static APIRET load_made(const char *signature, ULONG flags, ULONG bytes, PHMODULE hmod)
{
    char fail[CCHMAXPATH];
    HFILE hf;
    ULONG n;

    memset(image, 0, sizeof image);
    memcpy(image, "MZ", 2);
    word(E_LFANEW, NEW_HEADER);
    memcpy(image + NEW_HEADER, signature, 2);
    word(NEW_HEADER + FLAGS, flags);
    word(NEW_HEADER + OBJECTS, 0xC4);
    if (signature[0] == 'W') {
        word(NEW_HEADER + EXTENSION, EXT_AT);
        word(NEW_HEADER + EXT_AT, EXT_SIZE);
        word(NEW_HEADER + EXT_AT + 4, 0x00010001UL);     /* version 1, x86-64-v1 */
        word(NEW_HEADER + EXT_AT + 8, 0x00010000UL);     /* the image's address */
    }
    needs("DosOpen", DosOpen((PSZ)FILE_D, &hf, &n, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                             OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYREADWRITE, NULL));
    needs("DosWrite", DosWrite(hf, image, bytes, &n));
    DosClose(hf);
    return DosLoadModule((PSZ)fail, sizeof fail, (PSZ)full, hmod);
}

static APIRET load(const char *name)
{
    HMODULE hmod;
    char fail[CCHMAXPATH];
    return DosLoadModule((PSZ)fail, sizeof fail, (PSZ)name, &hmod);
}

static void loading(void)
{
    HMODULE hmod = 0, other = 0;
    HFILE hf;
    ULONG action, size = sizeof full - 1;
    PFN pfn;
    ULONG type;

    needs("DosQueryPathInfo", DosQueryPathInfo((PSZ)FILE_D, FIL_QUERYFULLNAME, full, sizeof full));

    E(DosLoadModule, ERROR_FILE_NOT_FOUND, "no such module", load(NO_MODULE));
    E(DosLoadModule, ERROR_FILE_NOT_FOUND, "no such file", load("C:\\" NO_MODULE ".DLL"));
    E(DosLoadModule, ERROR_PATH_NOT_FOUND, "no such folder", load("C:\\" NO_MODULE "\\X.DLL"));
    E(DosLoadModule, ERROR_PATH_NOT_FOUND, "no such drive", load("Q:\\X.DLL"));
    E(DosLoadModule, ERROR_INVALID_NAME, "a sign that no name has", load("C:\\ERR|ORS.DLL"));
    E(DosLoadModule, ERROR_INVALID_NAME, "no name", load(""));
    DosCreateDir((PSZ)FOLDER, NULL);
    E(DosLoadModule, ERROR_ACCESS_DENIED, "a folder", load(".\\" FOLDER));
    DosDeleteDir((PSZ)FOLDER);
    memset(long_text, 'A', sizeof long_text - 1);
    memcpy(long_text, "C:\\", 3);
    E(DosLoadModule, ERROR_FILENAME_EXCED_RANGE, "a name longer than a path", load(long_text));

    E(DosLoadModule, ERROR_INVALID_EXE_SIGNATURE, "a file that is no module", load_made("??", LIBRARY, SIZE, &hmod));
    E(DosLoadModule, ERROR_BAD_FORMAT, "a module cut short", load_made(OURS, LIBRARY, NEW_HEADER + 0x20, &hmod));
    E(DosLoadModule, ERROR_BAD_EXE_FORMAT, "a module of the other width", load_made(OTHERS, LIBRARY, SIZE, &hmod));
    E(DosLoadModule, ERROR_BAD_EXE_FORMAT, "a 16-bit module", load_made("NE", LIBRARY, SIZE, &hmod));
    E(DosLoadModule, ERROR_INVALID_MODULETYPE, "a program", load_made(OURS, PROGRAM, SIZE, &hmod));
    E(DosLoadModule, ERROR_EXE_MARKED_INVALID, "a module with link errors", load_made(OURS, LIBRARY | LINK_ERRORS, SIZE, &hmod));

    needs("DosLoadModule", load_made(OURS, LIBRARY, SIZE, &hmod));
    E(DosQueryProcAddr, ERROR_INVALID_ORDINAL, "no entry of the ordinal", DosQueryProcAddr(hmod, NO_ENTRY, NULL, &pfn));
    E(DosQueryProcAddr, ERROR_INVALID_NAME, "no entry of the name", DosQueryProcAddr(hmod, 0, (PSZ)"Nothing", &pfn));
    E(DosQueryProcAddr, ERROR_INVALID_NAME, "neither", DosQueryProcAddr(hmod, 0, NULL, &pfn));
    E(DosQueryProcAddr, ERROR_INVALID_HANDLE, "no such module", DosQueryProcAddr(NO_HMOD, 1, NULL, &pfn));
    E(DosQueryProcType, ERROR_INVALID_ORDINAL, "no entry of the ordinal", DosQueryProcType(hmod, NO_ENTRY, NULL, &type));
    E(DosQueryProcType, ERROR_INVALID_NAME, "no entry of the name", DosQueryProcType(hmod, 0, (PSZ)"Nothing", &type));
    E(DosQueryProcType, ERROR_INVALID_HANDLE, "no such module", DosQueryProcType(NO_HMOD, 1, NULL, &type));
    E(DosQueryModuleName, ERROR_BAD_LENGTH, "a name longer than its place", DosQueryModuleName(hmod, 4, full + size - 4));
    E(DosQueryModuleName, ERROR_INVALID_HANDLE, "no such module", DosQueryModuleName(NO_HMOD, 4, full + size - 4));
    E(DosQueryModuleHandle, ERROR_INVALID_NAME, "a module that is not loaded", DosQueryModuleHandle((PSZ)NO_MODULE, &other));
    needs("DosFreeModule", DosFreeModule(hmod));
    E(DosQueryModuleHandle, ERROR_INVALID_NAME, "a module that was freed", DosQueryModuleHandle((PSZ)full, &other));
    E(DosFreeModule, ERROR_INVALID_HANDLE, "a module that was freed", DosFreeModule(hmod));
    needs("DosQueryModuleHandle", DosQueryModuleHandle((PSZ)"DOSCALLS", &other));
    E(DosFreeModule, ERROR_INVALID_ACCESS, "a module it did not load", DosFreeModule(other));

    needs("DosOpen", DosOpen((PSZ)FILE_D, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS,
                             OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYREADWRITE, NULL));
    E(DosLoadModule, ERROR_SHARING_VIOLATION, "a file that is not to be read", load(full));
    DosClose(hf);
    DosDelete((PSZ)FILE_D);
}

static void looking(void)
{
    HMODULE hmod;
    ULONG object, offset, size;
    PVOID p;
    char name[CCHMAXPATH];

    E(DosQueryModFromEIP, ERROR_INVALID_ADDRESS, "an address in no module", DosQueryModFromEIP(&hmod, &object, sizeof name, (PCHAR)name, &offset, 1));
    E(DosQueryModFromEIP, ERROR_BUFFER_OVERFLOW, "a name longer than its place",
      DosQueryModFromEIP(&hmod, &object, 1, (PCHAR)name, &offset, (ULONG_PTR)looking));

    E(DosGetResource, ERROR_INVALID_HANDLE, "no such resource", DosGetResource(NULLHANDLE, RT_RCDATA, NO_ENTRY, &p));
    E(DosGetResource, ERROR_INVALID_HANDLE, "no such module", DosGetResource(NO_HMOD, RT_RCDATA, 1, &p));
    E(DosGetResource, ERROR_INVALID_PARAMETER, "an identifier over 65535", DosGetResource(NULLHANDLE, RT_RCDATA, 0x10001, &p));
    E(DosQueryResourceSize, ERROR_INVALID_HANDLE, "no such resource", DosQueryResourceSize(NULLHANDLE, RT_RCDATA, NO_ENTRY, &size));
    E(DosQueryResourceSize, ERROR_INVALID_PARAMETER, "an identifier over 65535", DosQueryResourceSize(NULLHANDLE, RT_RCDATA, 0x10001, &size));
    E(DosFreeResource, ERROR_ACCESS_DENIED, "no resource is there", DosFreeResource(name));
}

static void library_paths(void)
{
    static char was[LONGEST + 1];
    char path[LONGEST / 2 + 2];

    needs("DosQueryExtLIBPATH", DosQueryExtLIBPATH((PSZ)was, BEGIN_LIBPATH));
    E(DosQueryExtLIBPATH, ERROR_INVALID_PARAMETER, "neither path", DosQueryExtLIBPATH((PSZ)path, 0));
    E(DosSetExtLIBPATH, ERROR_INVALID_PARAMETER, "neither path", DosSetExtLIBPATH((PSZ)"C:\\", 0));
    memset(long_text, 'A', sizeof long_text - 1);
    E(DosSetExtLIBPATH, ERROR_INVALID_PARAMETER, "over 1024 bytes", DosSetExtLIBPATH((PSZ)long_text, BEGIN_LIBPATH));
    E(DosSetExtLIBPATH, ERROR_BAD_PATHNAME, "a sign that no path has", DosSetExtLIBPATH((PSZ)"C:\\ERR|ORS", BEGIN_LIBPATH));
    memset(path, 'A', LONGEST / 2 + 1);
    path[LONGEST / 2 + 1] = 0;
    needs("DosSetExtLIBPATH", DosSetExtLIBPATH((PSZ)path, BEGIN_LIBPATH));
    E(DosSetExtLIBPATH, ERROR_NOT_ENOUGH_MEMORY, "over 1024 bytes with the path it names",
      DosSetExtLIBPATH((PSZ)"%BeginLIBPATH%;%BeginLIBPATH%", BEGIN_LIBPATH));
    needs("DosSetExtLIBPATH", DosSetExtLIBPATH((PSZ)was, BEGIN_LIBPATH));
}

void modules(void)
{
    loading();
    looking();
    library_paths();
}
