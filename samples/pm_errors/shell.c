/* SPDX-License-Identifier: GPL-3.0-or-later */
/* shell.c - the errors of the calls on profiles, on starting programs and
 * on the Window List. */
#include <string.h>
#include "pm_errors.h"

#define OWN_INI   ((PCSZ)"PMERRORS.INI")
#define SYS_INI   "C:\\OS2\\OS2SYS.INI"
#define NO_SESSION 47111

/* The file `name`, neither a profile nor a program. */
static BOOL write_file(PCSZ name)
{
    HFILE file;
    ULONG done;
    if (DosOpen(name, &file, &done, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYREADWRITE, NULL) != NO_ERROR) return FALSE;
    DosWrite(file, "\377\377\377\377", 4, &done);
    return DosClose(file) == NO_ERROR && done == 4;
}

/* What the calls on values answer when PMERR_`error` is what is wrong. */
#define VALUES(ini, name, error, when) do { \
    P(PrfQueryProfileSize, PMERR_##error, when, !PrfQueryProfileSize(ini, app, name, &size)); \
    P(PrfQueryProfileData, PMERR_##error, when, (size = sizeof text, !PrfQueryProfileData(ini, app, name, text, &size))); \
    P(PrfQueryProfileInt, PMERR_##error, when, PrfQueryProfileInt(ini, app, name, 7) == 7); \
    P(PrfQueryProfileString, PMERR_##error, when, PrfQueryProfileString(ini, app, name, NULL, text, sizeof text) == 0); \
} while (0)
#define WRITES(ini, error, when) do { \
    P(PrfWriteProfileString, PMERR_##error, when, !PrfWriteProfileString(ini, app, key, value)); \
    P(PrfWriteProfileData, PMERR_##error, when, !PrfWriteProfileData(ini, app, key, text, 4)); \
} while (0)

static void values(void)
{
    PCSZ app = (PCSZ)"PmErrors", key = (PCSZ)"key", value = (PCSZ)"a value";
    CHAR text[40] = "data";
    ULONG size;
    HINI ini;

    P(PrfOpenProfile, PMERR_INVALID_PARM, "no name", PrfOpenProfile(hab, NULL) == NULLHANDLE);
    P(PrfOpenProfile, PMERR_OPENING_INI_FILE, "no such folder", PrfOpenProfile(hab, (PCSZ)"C:\\NOWHERE\\A.INI") == NULLHANDLE);
    P(PrfOpenProfile, PMERR_INI_FILE_IS_SYS_OR_USER, "the system's profile", PrfOpenProfile(hab, (PCSZ)SYS_INI) == NULLHANDLE);
    needs("a file", write_file(OWN_INI));
    P(PrfOpenProfile, PMERR_INI_FILE_CORRUPT, "a file that is no profile", PrfOpenProfile(hab, OWN_INI) == NULLHANDLE);
    DosDelete(OWN_INI);
    P(PrfCloseProfile, PMERR_INVALID_INI_FILE_HANDLE, "no such profile", !PrfCloseProfile((HINI)BAD));

    ini = PrfOpenProfile(hab, OWN_INI);
    needs("a profile", ini != NULLHANDLE && PrfWriteProfileString(ini, app, key, value));
    VALUES(ini, (PCSZ)"other", NOT_IN_IDX, "no such key");
    VALUES((HINI)BAD, key, INVALID_INI_FILE_HANDLE, "no such profile");
    WRITES((HINI)BAD, INVALID_INI_FILE_HANDLE, "no such profile");
    P(PrfQueryProfileSize, PMERR_INVALID_PARM, "no memory for the size", !PrfQueryProfileSize(ini, app, key, NULL));
    P(PrfQueryProfileData, PMERR_INVALID_PARM, "no memory for the data", (size = 4, !PrfQueryProfileData(ini, app, key, nothing, &size)));
    P(PrfQueryProfileInt, PMERR_INVALID_PARM, "no key", PrfQueryProfileInt(ini, app, NULL, 7) == 7);
    P(PrfQueryProfileString, PMERR_INVALID_PARM, "no memory for the text", PrfQueryProfileString(ini, app, key, NULL, nothing, 40) == 0);
    P(PrfQueryProfileString, PMERR_BUFFER_TOO_SMALL, "too little room", PrfQueryProfileString(ini, app, key, NULL, text, 4) == 4 && strcmp(text, "a v") == 0);
    P(PrfWriteProfileString, PMERR_INVALID_PARM, "no application", !PrfWriteProfileString(ini, NULL, key, value));
    P(PrfWriteProfileData, PMERR_INVALID_PARM, "no application", !PrfWriteProfileData(ini, NULL, key, text, 4));

    needs("another file", write_file(OWN_INI));
    VALUES(ini, key, INI_FILE_CORRUPT, "the file is no profile any more");
    WRITES(ini, INI_FILE_CORRUPT, "the file is no profile any more");
    needs("a folder in its place", DosDelete(OWN_INI) == NO_ERROR && DosCreateDir(OWN_INI, NULL) == NO_ERROR);
    VALUES(ini, key, OPENING_INI_FILE, "a folder has the file's name");
    WRITES(ini, OPENING_INI_FILE, "a folder has the file's name");
    PrfCloseProfile(ini);
    DosDeleteDir(OWN_INI);
}

static void profiles(void)
{
    CHAR user[4], sys[] = SYS_INI, other[] = "C:\\OTHER.INI", nowhere[] = "C:\\NOWHERE\\A.INI";
    PRFPROFILE both = { sizeof user, (PSZ)user, 0, NULL };

    P(PrfQueryProfile, PMERR_INVALID_PARM, "no structure", !PrfQueryProfile(hab, NULL));
    P(PrfQueryProfile, PMERR_BUFFER_TOO_SMALL, "too little room", !PrfQueryProfile(hab, &both));
    P(PrfReset, PMERR_INVALID_PARM, "no structure", !PrfReset(hab, NULL));
    both.pszUserName = (PSZ)other;
    both.pszSysName = (PSZ)other;
    P(PrfReset, PMERR_INVALID_PARM, "another system profile", !PrfReset(hab, &both));
    both.pszUserName = (PSZ)sys;
    both.pszSysName = (PSZ)sys;
    P(PrfReset, PMERR_INI_FILE_IS_SYS_OR_USER, "the system's profile as the user's", !PrfReset(hab, &both));
    both.pszUserName = (PSZ)nowhere;
    P(PrfReset, PMERR_OPENING_INI_FILE, "no such folder", !PrfReset(hab, &both));
}

static void program_list(void)
{
    PROGDETAILS details = { 0 };
    PROGTITLE titles;
    HPROGRAM none = (HPROGRAM)BAD;
    CHAR name[] = "C:\\PROGRAM.EXE";
    ULONG count;

    details.Length = sizeof details;
    P(PrfAddProgram, PMERR_INVALID_PARM, "no program in the details", PrfAddProgram(HINI_USER, &details, SGH_ROOT) == NULLHANDLE);
    P(PrfChangeProgram, PMERR_INVALID_PARM, "no details", !PrfChangeProgram(HINI_USER, none, NULL));
    details.pszExecutable = (PSZ)name;
    details.pszTitle = (PSZ)name;
    P(PrfAddProgram, PMERR_INVALID_INI_FILE_HANDLE, "the system's profile", PrfAddProgram(HINI_SYSTEM, &details, SGH_ROOT) == NULLHANDLE);
    P(PrfAddProgram, PMERR_INVALID_PROGRAM_HANDLE, "no such group", PrfAddProgram(HINI_USER, &details, none) == NULLHANDLE);
    P(PrfChangeProgram, PMERR_INVALID_INI_FILE_HANDLE, "the system's profile", !PrfChangeProgram(HINI_SYSTEM, none, &details));
    P(PrfChangeProgram, PMERR_INVALID_PROGRAM_HANDLE, "no such program", !PrfChangeProgram(HINI_USER, none, &details));
    P(PrfRemoveProgram, PMERR_INVALID_INI_FILE_HANDLE, "the system's profile", !PrfRemoveProgram(HINI_SYSTEM, none));
    P(PrfRemoveProgram, PMERR_INVALID_PROGRAM_HANDLE, "no such program", !PrfRemoveProgram(HINI_USER, none));
    P(PrfDestroyGroup, PMERR_INVALID_INI_FILE_HANDLE, "the system's profile", !PrfDestroyGroup(HINI_SYSTEM, none));
    P(PrfDestroyGroup, PMERR_INVALID_PROGRAM_HANDLE, "no such group", !PrfDestroyGroup(HINI_USER, none));
    P(PrfQueryDefinition, PMERR_INVALID_INI_FILE_HANDLE, "the system's profile", PrfQueryDefinition(HINI_SYSTEM, none, &details, sizeof details) == 0);
    P(PrfQueryDefinition, PMERR_INVALID_PROGRAM_HANDLE, "no such program", PrfQueryDefinition(HINI_USER, none, &details, sizeof details) == 0);
    P(PrfQueryProgramTitles, PMERR_INVALID_INI_FILE_HANDLE, "the system's profile", PrfQueryProgramTitles(HINI_SYSTEM, none, &titles, sizeof titles, &count) == 0);

    none = PrfAddProgram(HINI_USER, &details, SGH_ROOT);
    needs("a program of the list", none != NULLHANDLE);
    P(PrfQueryDefinition, PMERR_BUFFER_TOO_SMALL, "too little room", PrfQueryDefinition(HINI_USER, none, &details, 8) == 0);
    P(PrfQueryDefinition, PMERR_INVALID_PARM, "no memory at the buffer", PrfQueryDefinition(HINI_USER, none, nothing, 1000) == 0);
    P(PrfQueryProgramTitles, PMERR_BUFFER_TOO_SMALL, "too little room", PrfQueryProgramTitles(HINI_USER, SGH_ROOT, &titles, 4, &count) == 0);
    P(PrfQueryProgramTitles, PMERR_INVALID_PARM, "no memory at the buffer", PrfQueryProgramTitles(HINI_USER, SGH_ROOT, nothing, 1000, &count) == 0);
    PrfRemoveProgram(HINI_USER, none);
}

static void programs(void)
{
    PROGDETAILS details = { 0 };
    CHAR missing[] = "C:\\NOWHERE\\MISSING.EXE", text[] = "PMERRORS.EXE";

    details.Length = sizeof details;
    P(WinStartApp, PMERR_INVALID_PARAMETERS, "no details", WinStartApp(NULLHANDLE, NULL, NULL, NULL, 0) == NULLHANDLE);
    P(WinStartApp, PMERR_INVALID_PARAMETERS, "no program in them", WinStartApp(NULLHANDLE, &details, NULL, NULL, 0) == NULLHANDLE);
    details.pszExecutable = (PSZ)missing;
    P(WinStartApp, PMERR_INVALID_PARAMETERS, "an option there is not", WinStartApp(NULLHANDLE, &details, NULL, NULL, 0x8000) == NULLHANDLE);
    P(WinStartApp, PMERR_INVALID_WINDOW, "no such window to tell", WinStartApp(BAD_HWND, &details, NULL, NULL, 0) == NULLHANDLE);
    P(WinStartApp, PMERR_DOS_ERROR, "no such file", WinStartApp(NULLHANDLE, &details, NULL, NULL, 0) == NULLHANDLE);
    details.pszExecutable = (PSZ)text;
    needs("a file", write_file((PCSZ)text));
    P(WinStartApp, PMERR_INVALID_APPL, "a file that is no program", WinStartApp(NULLHANDLE, &details, NULL, NULL, 0) == NULLHANDLE);
    DosDelete((PCSZ)text);
    details.progt.progc = 99;
    P(WinStartApp, PMERR_INVALID_APPL, "no such kind of program", WinStartApp(NULLHANDLE, &details, NULL, NULL, 0) == NULLHANDLE);
    P(WinTerminateApp, PMERR_INVALID_HAPP, "no such application", !WinTerminateApp((HAPP)BAD));
}

static void window_list(void)
{
    SWCNTRL entry = { 0 };
    SWBLOCK block;
    HSWITCH own, none = (HSWITCH)BAD;
    CHAR text[8];
    SWP place;

    strcpy(entry.szSwtitle, "PM errors");
    own = WinAddSwitchEntry(&entry);
    needs("an entry", own != NULLHANDLE);
    P(WinAddSwitchEntry, PMERR_INVALID_PARM, "no structure", WinAddSwitchEntry(NULL) == NULLHANDLE);
    P(WinCreateSwitchEntry, PMERR_INVALID_PARM, "no structure", WinCreateSwitchEntry(hab, NULL) == NULLHANDLE);
    P(WinChangeSwitchEntry, PMERR_INVALID_PARM, "no structure", WinChangeSwitchEntry(own, NULL) == PMERR_INVALID_PARM);
    entry.hwnd = client;
    P(WinAddSwitchEntry, PMERR_INVALID_WINDOW, "a window that is no frame", WinAddSwitchEntry(&entry) == NULLHANDLE);
    P(WinCreateSwitchEntry, PMERR_INVALID_WINDOW, "a window that is no frame", WinCreateSwitchEntry(hab, &entry) == NULLHANDLE);
    P(WinChangeSwitchEntry, PMERR_INVALID_WINDOW, "a window that is no frame", WinChangeSwitchEntry(own, &entry) == PMERR_INVALID_WINDOW);
    entry.hwnd = frame;
    entry.idSession = NO_SESSION;
    P(WinAddSwitchEntry, PMERR_INVALID_SESSION_ID, "no such session", WinAddSwitchEntry(&entry) == NULLHANDLE);
    P(WinCreateSwitchEntry, PMERR_INVALID_SESSION_ID, "no such session", WinCreateSwitchEntry(hab, &entry) == NULLHANDLE);
    P(WinChangeSwitchEntry, PMERR_INVALID_SESSION_ID, "no such session", WinChangeSwitchEntry(own, &entry) == PMERR_INVALID_SESSION_ID);
    P(WinChangeSwitchEntry, PMERR_INVALID_SWITCH_HANDLE, "no such entry", WinChangeSwitchEntry(none, &entry) == PMERR_INVALID_SWITCH_HANDLE);
    P(WinQuerySwitchEntry, PMERR_INVALID_SWITCH_HANDLE, "no such entry", WinQuerySwitchEntry(none, &entry) == PMERR_INVALID_SWITCH_HANDLE);
    P(WinQuerySwitchEntry, PMERR_INVALID_PARM, "no structure", WinQuerySwitchEntry(own, NULL) == PMERR_INVALID_PARM);
    P(WinQuerySwitchHandle, PMERR_NO_HANDLE, "a program without an entry", WinQuerySwitchHandle(NULLHANDLE, NO_SESSION) == NULLHANDLE);
    P(WinQuerySwitchList, PMERR_INVALID_PARM, "too little room for the count", WinQuerySwitchList(hab, &block, 2) == 0);
    P(WinSwitchToProgram, PMERR_INVALID_SWITCH_HANDLE, "no such entry", WinSwitchToProgram(none) == PMERR_INVALID_SWITCH_HANDLE);
    P(WinSwitchToProgram, PMERR_INVALID_WINDOW, "an entry without a window", WinSwitchToProgram(own) == PMERR_INVALID_WINDOW);
    WinRemoveSwitchEntry(own);
    P(WinRemoveSwitchEntry, PMERR_INVALID_SWITCH_HANDLE, "no such entry", WinRemoveSwitchEntry(own) == PMERR_INVALID_SWITCH_HANDLE);
    P(WinQuerySessionTitle, PMERR_INVALID_SESSION_ID, "no such session", WinQuerySessionTitle(hab, NO_SESSION, (PSZ)text, sizeof text) == PMERR_INVALID_SESSION_ID);
    P(WinQuerySessionTitle, PMERR_INVALID_PARAMETERS, "no memory for the title", WinQuerySessionTitle(hab, 0, NULL, 8) == PMERR_INVALID_PARAMETERS);
    P(WinQueryTaskTitle, PMERR_INVALID_SESSION_ID, "no such session", WinQueryTaskTitle(NO_SESSION, (PSZ)text, sizeof text) == PMERR_INVALID_SESSION_ID);
    P(WinQueryTaskTitle, PMERR_INVALID_PARAMETERS, "no memory for the title", WinQueryTaskTitle(0, NULL, 8) == PMERR_INVALID_PARAMETERS);
    P(WinQueryTaskSizePos, PMERR_INVALID_SESSION_ID, "no such session", WinQueryTaskSizePos(hab, NO_SESSION, &place) == PMERR_INVALID_SESSION_ID);
    P(WinQueryTaskSizePos, PMERR_INVALID_PARAMETERS, "no structure", WinQueryTaskSizePos(hab, 0, NULL) == PMERR_INVALID_PARAMETERS);
}

void shell(void)
{
    values();
    profiles();
    program_list();
    programs();
    window_list();
}
