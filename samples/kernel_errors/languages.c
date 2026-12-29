/* SPDX-License-Identifier: GPL-3.0-or-later */
/* languages.c - the errors of the calls on languages, code pages and
 * messages. */
#include <stdio.h>
#include <string.h>
#include "kernel_errors.h"

#define COUNTRY_NONE  999UL
#define CODEPAGE_NONE 999UL
#define FILE_NONE     "C:\\ERRNONE.MSG"
#define FILE_WRONG    "C:\\ERRWRONG.MSG"
#define FILE_FOLDER   "C:\\ERRDIR.MSG"
#define FILE_GOOD     "C:\\ERRGOOD.MSG"
#define PIPE          "\\PIPE\\ERRORS\\MESSAGE"

/* A message file of Warpine's: message 1, and no message 2. */
static const struct {
    char   magic[8];
    USHORT version, codepage;
    char   component[4];
    ULONG  first, count, index, size;
    ULONG  at1, len1, at2, len2;
    char   text[8];
} good = { { 'W', 'A', 'R', 'P', 'M', 'S', 'G', 0x1A }, 1, 850, "ERR", 1, 2, 32, 56, 48, 7, 0, 0, "IHello!" };

static BYTE  area[256];
static ULONG got;

static void put_file(const char *name, const void *data, ULONG cb)
{
    HFILE hf;
    ULONG n;
    needs("DosOpen", DosOpen((PSZ)name, &hf, &n, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                             OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL));
    needs("DosWrite", DosWrite(hf, (PVOID)data, cb, &n));
    DosClose(hf);
}

static void code_pages(void)
{
    ULONG page;
    E(DosQueryCp, ERROR_CPLIST_TOO_SMALL, "3 bytes", DosQueryCp(3, &page, &got));
    E(DosSetProcessCp, ERROR_INVALID_CODE_PAGE, "no such code page", DosSetProcessCp(CODEPAGE_NONE));
}

static void tables(void)
{
    COUNTRYCODE country = { COUNTRY_NONE, 0 }, codepage = { 0, CODEPAGE_NONE }, japanese = { 81, 932 };
    PCOUNTRYINFO info = (PCOUNTRYINFO)area;

    E(DosQueryCtryInfo, ERROR_NLS_NO_CTRY_CODE, "no such country", DosQueryCtryInfo(sizeof(COUNTRYINFO), &country, info, &got));
    E(DosQueryCtryInfo, ERROR_CODE_PAGE_NOT_FOUND, "no such code page", DosQueryCtryInfo(sizeof(COUNTRYINFO), &codepage, info, &got));
    E(DosQueryCtryInfo, ERROR_NLS_TABLE_TRUNCATED, "39 bytes", DosQueryCtryInfo(39, &japanese, info, &got));
    needs("DosQueryCtryInfo of 40 bytes", DosQueryCtryInfo(40, &japanese, info, &got));
    E(DosQueryDBCSEnv, ERROR_NLS_NO_CTRY_CODE, "no such country", DosQueryDBCSEnv(sizeof area, &country, (PCHAR)area));
    E(DosQueryDBCSEnv, ERROR_CODE_PAGE_NOT_FOUND, "no such code page", DosQueryDBCSEnv(sizeof area, &codepage, (PCHAR)area));
    E(DosQueryDBCSEnv, ERROR_NLS_TABLE_TRUNCATED, "2 bytes", DosQueryDBCSEnv(2, &japanese, (PCHAR)area));
    E(DosMapCase, ERROR_NLS_NO_CTRY_CODE, "no such country", DosMapCase(1, &country, (PCHAR)area));
    E(DosMapCase, ERROR_CODE_PAGE_NOT_FOUND, "no such code page", DosMapCase(1, &codepage, (PCHAR)area));
    E(DosQueryCollate, ERROR_NLS_NO_CTRY_CODE, "no such country", DosQueryCollate(sizeof area, &country, (PCHAR)area, &got));
    E(DosQueryCollate, ERROR_CODE_PAGE_NOT_FOUND, "no such code page", DosQueryCollate(sizeof area, &codepage, (PCHAR)area, &got));
    E(DosQueryCollate, ERROR_NLS_TABLE_TRUNCATED, "255 bytes", DosQueryCollate(255, &japanese, (PCHAR)area, &got));
}

static APIRET get(const char *file, ULONG number, ULONG strings, ULONG cb)
{
    static PCHAR table[10] = { "", "", "", "", "", "", "", "", "", "" };
    return DosGetMessage(table, strings, (PCHAR)area, cb, number, (PCSZ)file, &got);
}

static APIRET codepages(const char *file, ULONG cb) { return DosQueryMessageCP((PCHAR)area, cb, (PCSZ)file, &got); }

static void message_files(void)
{
    static char long_name[300];

    memset(long_name, 'N', sizeof long_name - 1);
    put_file(FILE_WRONG, "no messages", 11);
    put_file(FILE_GOOD, &good, sizeof good);
    needs("DosCreateDir", DosCreateDir((PSZ)FILE_FOLDER, NULL));

    E(DosGetMessage, ERROR_FILE_NOT_FOUND, "no such file", get(FILE_NONE, 1, 0, sizeof area));
    E(DosGetMessage, ERROR_FILENAME_EXCED_RANGE, "a name of 299 bytes", get(long_name, 1, 0, sizeof area));
    E(DosGetMessage, ERROR_MR_UN_ACC_MSGF, "a folder", get(FILE_FOLDER, 1, 0, sizeof area));
    E(DosGetMessage, ERROR_MR_INV_MSGF_FORMAT, "a file of another kind", get(FILE_WRONG, 1, 0, sizeof area));
    E(DosGetMessage, ERROR_MR_MID_NOT_FOUND, "no such message", get(FILE_GOOD, 2, 0, sizeof area));
    E(DosGetMessage, ERROR_MR_MSG_TOO_LONG, "4 bytes for it", get(FILE_GOOD, 1, 0, 4));
    E(DosGetMessage, ERROR_MR_INV_IVCOUNT, "ten strings", get(FILE_GOOD, 1, 10, sizeof area));
    E(DosGetMessage, ERROR_INVALID_PARAMETER, "no area", DosGetMessage(NULL, 0, NULL, 10, 1, (PCSZ)FILE_GOOD, &got));
    needs("DosGetMessage", get(FILE_GOOD, 1, 0, sizeof area));

    E(DosQueryMessageCP, ERROR_FILE_NOT_FOUND, "no such file", codepages(FILE_NONE, sizeof area));
    E(DosQueryMessageCP, ERROR_FILENAME_EXCED_RANGE, "a name of 299 bytes", codepages(long_name, sizeof area));
    E(DosQueryMessageCP, ERROR_MR_UN_ACC_MSGF, "a folder", codepages(FILE_FOLDER, sizeof area));
    E(DosQueryMessageCP, ERROR_MR_INV_MSGF_FORMAT, "a file of another kind", codepages(FILE_WRONG, sizeof area));
    E(DosQueryMessageCP, ERROR_BUFFER_OVERFLOW, "7 bytes for it", codepages(FILE_GOOD, 7));
    needs("DosQueryMessageCP", codepages(FILE_GOOD, 8));

    DosDelete((PSZ)FILE_WRONG);
    DosDelete((PSZ)FILE_GOOD);
    DosDeleteDir((PSZ)FILE_FOLDER);
}

static void messages(void)
{
    static PCHAR table[10] = { "", "", "", "", "", "", "", "", "", "" };
    static char  words[400];
    HPIPE server;
    HFILE client;
    ULONG n;
    APIRET rc = NO_ERROR;

    E(DosInsertMessage, ERROR_MR_INV_IVCOUNT, "ten strings", DosInsertMessage(table, 10, (PCSZ)"%1", 2, (PCHAR)area, sizeof area, &got));
    E(DosInsertMessage, ERROR_MR_MSG_TOO_LONG, "4 bytes for 5", DosInsertMessage(table, 0, (PCSZ)"Hello", 5, (PCHAR)area, 4, &got));
    E(DosInsertMessage, ERROR_INVALID_PARAMETER, "no area", DosInsertMessage(table, 0, (PCSZ)"Hello", 5, NULL, 5, &got));

    E(DosPutMessage, ERROR_INVALID_HANDLE, "no such handle", DosPutMessage(0x6FFF, 0, (PCCH) ""));
    E(DosPutMessage, ERROR_INVALID_PARAMETER, "no message", DosPutMessage(1, 5, NULL));
    memset(words, 'w', sizeof words);
    needs("DosCreateNPipe", DosCreateNPipe((PSZ)PIPE, &server, NP_ACCESS_DUPLEX, NP_NOWAIT | NP_TYPE_BYTE | 1, 512, 512, 0));
    DosConnectNPipe(server);
    needs("DosOpen", DosOpen((PSZ)PIPE, &client, &n, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS, OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL));
    for (n = 0; n < 1000 && rc == NO_ERROR; n++) rc = DosPutMessage(server, sizeof words, words);
    E(DosPutMessage, ERROR_MR_UN_PERFORM, "a full pipe that is not to be waited for", rc);
    DosClose(client);
    DosClose(server);
}

void languages(void)
{
    code_pages();
    tables();
    message_files();
    messages();
}
