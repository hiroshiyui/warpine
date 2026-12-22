/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_struct_test - structures a WE program passes laid out for 64-bit code
 * (ADR-0180 addendum, robustness part 11; Warpine's own layouts): an EAOP2
 * to DosOpen, DosCreateDir, DosQueryPathInfo and DosSetPathInfo, FILELOCKL
 * to DosSetFileLocksL, LISTIO / LISTIOL arrays to DosListIO / DosListIOL,
 * PRFPROFILE to PrfQueryProfile; an EAOP2 pointer above 4 GB refused;
 * PROGDETAILS to WinStartApp (starting itself with "startapp", which
 * writes C:\WESTRUCT.APP) and to the program list's calls (ADR-0180
 * addendum part 15). Each check prints an ok / FAIL line through DosWrite,
 * then "done N/M". */
#define INCL_DOS
#include <os2.h>
#include <string.h>

static int passed, total;

static void say(const char *s)
{
    ULONG n;
    DosWrite(1, (PVOID)s, strlen(s), &n);
}

static void check(const char *what, int ok)
{
    total++;
    if (ok) passed++;
    say("we_struct_test: ");
    say(what);
    say(ok ? ": ok\n" : ": FAIL\n");
}

/* An FEA2LIST of one EA `name` = `value` in `buf`. */
static PFEA2LIST one_ea(char *buf, const char *name, const char *value)
{
    PFEA2LIST list = (PFEA2LIST)buf;
    PFEA2 fea = list->list;
    fea->oNextEntryOffset = 0;
    fea->fEA = 0;
    fea->cbName = (BYTE)strlen(name);
    fea->cbValue = (USHORT)strlen(value);
    memcpy(fea->szName, name, fea->cbName + 1);
    memcpy(fea->szName + fea->cbName + 1, value, fea->cbValue);
    list->cbList = (ULONG)(sizeof(ULONG) + offsetof(FEA2, szName) + fea->cbName + 1 + fea->cbValue);
    return list;
}

/* EA `name` of `path` into `value` (at most `cb`); its length, or -1. */
static int query_ea(const char *path, const char *name, char *value, int cb)
{
    union { GEA2LIST l; char b[64]; } gea;
    union { FEA2LIST l; char b[256]; } fea;
    EAOP2 op;
    PFEA2 f = fea.l.list;
    gea.l.cbList = sizeof(gea.b);
    gea.l.list[0].oNextEntryOffset = 0;
    gea.l.list[0].cbName = (BYTE)strlen(name);
    memcpy(gea.l.list[0].szName, name, strlen(name) + 1);
    fea.l.cbList = sizeof(fea.b);
    op.fpGEA2List = &gea.l;
    op.fpFEA2List = &fea.l;
    op.oError = 0;
    if (DosQueryPathInfo(path, FIL_QUERYEASFROMLIST, &op, sizeof(op)) != NO_ERROR) return -1;
    if (f->cbValue > cb) return -1;
    memcpy(value, f->szName + f->cbName + 1, f->cbValue);
    return f->cbValue;
}

/* Started by WinStartApp: leave a file for the parent to find. */
static int run_startapp(void)
{
    HFILE hf;
    ULONG action, n;
    if (DosOpen("C:\\WESTRUCT.APP", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYNONE, NULL) != NO_ERROR) return 1;
    DosWrite(hf, (PVOID)"started", 7, &n);
    DosClose(hf);
    return 0;
}

int main(int argc, char **argv)
{
    char eabuf[128], value[32];
    EAOP2 op;
    HFILE hf;
    ULONG action, n;
    int len;

    if (argc > 1 && strcmp(argv[1], "startapp") == 0) return run_startapp();

    /* DosOpen with an EAOP2: the file is made with its EA. */
    op.fpGEA2List = NULL;
    op.fpFEA2List = one_ea(eabuf, "WE.TEST", "hello");
    op.oError = 0;
    check("DosOpen with an EAOP2", DosOpen("C:\\WESTRUCT.DAT", &hf, &action, 0, FILE_NORMAL,
          OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
          OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, &op) == NO_ERROR);
    len = query_ea("C:\\WESTRUCT.DAT", "WE.TEST", value, sizeof(value));
    check("DosQueryPathInfo reads the EA back", len == 5 && memcmp(value, "hello", 5) == 0);

    /* DosSetPathInfo(FIL_QUERYEASIZE) with an EAOP2. */
    op.fpFEA2List = one_ea(eabuf, "WE.TWO", "second");
    check("DosSetPathInfo with an EAOP2", DosSetPathInfo("C:\\WESTRUCT.DAT", FIL_QUERYEASIZE, &op, sizeof(op), 0) == NO_ERROR);
    len = query_ea("C:\\WESTRUCT.DAT", "WE.TWO", value, sizeof(value));
    check("the EA it set is there", len == 6 && memcmp(value, "second", 6) == 0);

    /* DosCreateDir with an EAOP2. */
    DosDeleteDir("C:\\WESTRUCT.DIR");
    op.fpFEA2List = one_ea(eabuf, "WE.DIR", "folder");
    check("DosCreateDir with an EAOP2", DosCreateDir("C:\\WESTRUCT.DIR", &op) == NO_ERROR);
    len = query_ea("C:\\WESTRUCT.DIR", "WE.DIR", value, sizeof(value));
    check("the directory has its EA", len == 6 && memcmp(value, "folder", 6) == 0);

    /* FILELOCKL: lock a range, then unlock it. */
    {
        FILELOCKL lock = { 0, 16 }, none = { 0, 0 };
        check("DosSetFileLocksL locks", DosSetFileLocksL(hf, &none, &lock, 0, 0) == NO_ERROR);
        check("DosSetFileLocksL unlocks", DosSetFileLocksL(hf, &lock, &none, 0, 0) == NO_ERROR);
    }

    /* DosListIO: two writes, then a read of both; Actual and RetCode
     * come back into the 64-bit entries. */
    {
        LISTIO io[2];
        char a[5] = "abcd", b[5] = "efgh", got[8];
        memset(io, 0, sizeof(io));
        io[0].hFile = hf; io[0].CmdFlag = LISTIO_WRITE | FILE_BEGIN; io[0].Offset = 0; io[0].pBuffer = a; io[0].NumBytes = 4;
        io[1].hFile = hf; io[1].CmdFlag = LISTIO_WRITE | FILE_BEGIN; io[1].Offset = 4; io[1].pBuffer = b; io[1].NumBytes = 4;
        check("DosListIO writes", DosListIO(LISTIO_ORDERED, 2, io) == NO_ERROR
              && io[0].Actual == 4 && io[1].Actual == 4 && io[1].RetCode == NO_ERROR && io[1].pBuffer == b);
        memset(io, 0, sizeof(io));
        io[0].hFile = hf; io[0].CmdFlag = LISTIO_READ | FILE_BEGIN; io[0].Offset = 0; io[0].pBuffer = got; io[0].NumBytes = 8;
        check("DosListIO reads", DosListIO(LISTIO_ORDERED, 1, io) == NO_ERROR && io[0].Actual == 8
              && memcmp(got, "abcdefgh", 8) == 0);
    }
    {
        LISTIOL io;
        char got[4];
        memset(&io, 0, sizeof(io));
        io.hFile = hf; io.CmdFlag = LISTIO_READ | FILE_BEGIN; io.Offset = 4; io.pBuffer = got; io.NumBytes = 4;
        check("DosListIOL reads at a 64-bit offset", DosListIOL(LISTIO_ORDERED, 1, &io) == NO_ERROR && io.Actual == 4
              && memcmp(got, "efgh", 4) == 0);
    }
    DosClose(hf);

    /* DosFindFirst at FIL_QUERYEASFROMLIST: the 64-bit EAOP2 at the
     * buffer's start, then the entry with its FEA2LIST (part 16). */
    {
        union { GEA2LIST l; char b[64]; } gea;
        union { EAOP2 op; char b[512]; } find;
        HDIR hdir = HDIR_CREATE;
        ULONG count = 1;
        APIRET rc;
        gea.l.cbList = sizeof(gea.b);
        gea.l.list[0].oNextEntryOffset = 0;
        gea.l.list[0].cbName = 7;
        memcpy(gea.l.list[0].szName, "WE.TEST", 8);
        memset(&find, 0, sizeof(find));
        find.op.fpGEA2List = &gea.l;
        rc = DosFindFirst("C:\\WESTRUCT.DAT", &hdir, FILE_NORMAL, &find, sizeof(find), &count, FIL_QUERYEASFROMLIST);
        {
            /* After the EAOP2: oNextEntryOffset, FILESTATUS3 (24), the
             * FEA2LIST, cchName, achName. */
            char *entry = find.b + sizeof(EAOP2);
            PFEA2LIST list = (PFEA2LIST)(entry + 4 + 24);
            PFEA2 f = list->list;
            char *name = (char *)list + list->cbList;
            check("DosFindFirst at FIL_QUERYEASFROMLIST with a 64-bit EAOP2",
                  rc == NO_ERROR && count == 1 && f->cbName == 7 && f->cbValue == 5
                  && memcmp(f->szName + 8, "hello", 5) == 0 && name[0] == 12 && memcmp(name + 1, "WESTRUCT.DAT", 12) == 0);
        }
        DosFindClose(hdir);
        /* The list of names in the reservation area at 512 GB (in the pool
         * where the host gives none): the same entry (review of round
         * thirty-eight: the call refused it there). */
        {
            PVOID far = NULL;
            union { EAOP2 op; char b[512]; } again;
            if (DosAllocMem(&far, 4096, PAG_COMMIT | PAG_READ | PAG_WRITE | WRP_OBJ_AREA) != NO_ERROR)
                DosAllocMem(&far, 4096, PAG_COMMIT | PAG_READ | PAG_WRITE | OBJ_ANY);
            if (far) memcpy(far, &gea, sizeof(gea));
            memset(&again, 0, sizeof(again));
            again.op.fpGEA2List = (PGEA2LIST)far;
            hdir = HDIR_CREATE;
            count = 1;
            rc = far ? DosFindFirst("C:\\WESTRUCT.DAT", &hdir, FILE_NORMAL, &again, sizeof(again), &count, FIL_QUERYEASFROMLIST) : 1;
            check("... and with its list of names past 4 GB", rc == NO_ERROR && count == 1
                  && memcmp(again.b + sizeof(EAOP2), find.b + sizeof(EAOP2), 64) == 0);
            DosFindClose(hdir);
            if (far) DosFreeMem(far);
        }
    }

    /* PRFPROFILE: the profiles' names and their lengths. */
    {
        char user[260], sys[260];
        PRFPROFILE prf = { sizeof(user), user, sizeof(sys), sys };
        check("PrfQueryProfile fills PRFPROFILE", PrfQueryProfile(0, &prf) && prf.cchUserName > 4
              && prf.cchUserName <= sizeof(user) && strstr(user, ".INI") != NULL);
    }

    /* A pointer above 4 GB, past the high-memory window (ADR-0187), in an
     * EAOP2 is refused, not cut. */
    op.fpGEA2List = NULL;
    op.fpFEA2List = (PFEA2LIST)0x200000000UL;
    n = DosCreateDir("C:\\WESTRUCT.HI", &op);
    check("an EAOP2 pointer above 4 GB is refused", n == ERROR_INVALID_PARAMETER);

    /* PROGDETAILS: WinStartApp starts this program again, its strings
     * through the 64-bit pointers; the program list (empty) takes it. */
    {
        PTIB tib;
        PPIB pib;
        char self[260];
        PROGDETAILS pd;
        FILESTATUS3 fs;
        HAPP happ;
        int i, found = 0;
        DosGetInfoBlocks(&tib, &pib);
        DosQueryModuleName(pib->pib_hmte, sizeof(self), self);
        DosDelete("C:\\WESTRUCT.APP");
        memset(&pd, 0, sizeof(pd));
        pd.Length = sizeof(pd);
        pd.progt.progc = PROG_DEFAULT;
        pd.pszTitle = "we_struct_test child";
        pd.pszExecutable = self;
        pd.pszParameters = "startapp";
        happ = WinStartApp(NULLHANDLE, &pd, NULL, NULL, 0);
        for (i = 0; i < 100 && !found; i++) {
            found = DosQueryPathInfo("C:\\WESTRUCT.APP", FIL_STANDARD, &fs, sizeof(fs)) == NO_ERROR;
            if (!found) DosSleep(50);
        }
        check("PROGDETAILS is 96 bytes", sizeof(PROGDETAILS) == 96);
        check("WinStartApp with a 64-bit PROGDETAILS starts the program", happ != NULLHANDLE && found);
        {
            HPROGRAM hprog = PrfAddProgram(HINI_USERPROFILE, &pd, SGH_ROOT);
            check("PrfAddProgram takes a 64-bit PROGDETAILS", hprog != NULLHANDLE);
            check("PrfRemoveProgram removes it", PrfRemoveProgram(HINI_USERPROFILE, hprog));
        }
        DosDelete("C:\\WESTRUCT.APP");
    }

    {
        char line[48] = "we_struct_test: done ";
        char *p = line + strlen(line);
        *p++ = (char)('0' + passed / 10); *p++ = (char)('0' + passed % 10); *p++ = '/';
        *p++ = (char)('0' + total / 10); *p++ = (char)('0' + total % 10); *p++ = '\n'; *p = 0;
        say(line);
    }
    return passed == total ? 0 : 1;
}
