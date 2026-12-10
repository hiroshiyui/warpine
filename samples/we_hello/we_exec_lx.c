/* SPDX-License-Identifier: GPL-3.0-or-later */
/* samples/we_hello/we_exec_lx.c - LX and WE programs side by side
 * (ADR-0180 point 7 and its addendum): this 32-bit LX program, built by
 * GCC or clang with the SDK, looks at we_hello.exe beside it with
 * DosQueryAppType (WRP_FAPPTYP_WE), starts it with DosExecPgm in its
 * "child" mode, and the WE child starts this program back as its
 * grandchild, which ends with 11; the child ends with 9 when it saw 11.
 * Then WinStartApp starts it in its "startapp" mode, which writes
 * C:\WESTART.TXT; this program waits for that file.
 * ok / FAIL lines, then "we_exec_lx: done N/M". */
#include <os2.h>
#include <stdio.h>
#include <string.h>

static int passed, total;

static void check(int ok, const char *what)
{
    total++;
    if (ok) passed++;
    printf("%s %s\n", ok ? "ok  " : "FAIL", what);
}

/* The path of the program `name` beside this one. */
static int sibling(const char *name, char *path, ULONG cb)
{
    PTIB tib;
    PPIB pib;
    if (DosGetInfoBlocks(&tib, &pib) != NO_ERROR || DosQueryModuleName(pib->pib_hmte, cb, path) != NO_ERROR) return 0;
    char *slash = strrchr(path, '\\');
    if (!slash || strlen(name) + (size_t)(slash + 1 - path) >= cb) return 0;
    strcpy(slash + 1, name);
    return 1;
}

int main(int argc, char **argv)
{
    if (argc >= 2 && strcmp(argv[1], "grandchild") == 0) {
        printf("we_exec_lx: the grandchild, started by a WE program\n");
        return 11;
    }
    char we[CCHMAXPATH], me[CCHMAXPATH], block[CCHMAXPATH + 16], fail[64];
    ULONG flags = 0;
    RESULTCODES res = {0, 0};
    check(sibling("WE_HELLO.EXE", we, sizeof we) && sibling("WE_EXEC_LX.EXE", me, sizeof me), "the programs' paths");
    check(DosQueryAppType(we, &flags) == NO_ERROR && (flags & WRP_FAPPTYP_WE) && (flags & 7) == 1,
          "DosQueryAppType marks the WE program, a text-mode one");
    flags = 0;
    check(DosQueryAppType(me, &flags) == NO_ERROR && !(flags & WRP_FAPPTYP_WE), "an LX program carries no WE mark");
    memset(block, 0, sizeof block);
    strcpy(block, we);
    strcpy(block + strlen(we) + 1, "child");
    APIRET rc = DosExecPgm(fail, sizeof fail, EXEC_SYNC, block, NULL, &res, we);
    check(rc == NO_ERROR && res.codeTerminate == 0, "DosExecPgm starts the WE program");
    check(res.codeResult == 9, "the WE child started an LX grandchild, which ended with 11");
    /* WinStartApp: the same start, through PM's call; no notify window, so
       the WE program's mark is what is waited for. */
    PROGDETAILS pd;
    memset(&pd, 0, sizeof pd);
    pd.Length = sizeof pd;
    pd.progt.progc = PROG_DEFAULT;
    pd.pszExecutable = we;
    pd.pszStartupDir = "C:\\";
    DosDelete("C:\\WESTART.TXT");
    HAPP happ = WinStartApp(NULLHANDLE, &pd, "startapp", NULL, 0);
    char mark[64] = {0};
    for (int tries = 0; happ && tries < 100 && !mark[0]; tries++) {
        HFILE hf;
        ULONG action, n = 0;
        DosSleep(100);
        if (DosOpen("C:\\WESTART.TXT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW,
                    OPEN_ACCESS_READONLY | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR) {
            DosRead(hf, mark, sizeof mark - 1, &n);
            DosClose(hf);
            if (n < sizeof mark) mark[n] = 0;
        }
    }
    check(happ != NULLHANDLE && strcmp(mark, "started by WinStartApp") == 0, "WinStartApp starts the WE program");
    DosDelete("C:\\WESTART.TXT");
    printf("we_exec_lx: done %d/%d\n", passed, total);
    return passed == total ? 0 : 1;
}
