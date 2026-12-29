/* SPDX-License-Identifier: GPL-3.0-or-later */
/* we_big_test - a memory object of 4 GB and more in a WE program (round
 * thirty-three, ADR-0210 addendum 2026-12-20): Warpine's memory calls
 * with 64-bit sizes, WrpAllocMem / WrpSetMem / WrpQueryMem (WARPINE.48 to
 * 50), whose sizes are ULONGLONGs behind a pointer.
 *   - 6 GB reserved in the reservation area (WRP_OBJ_AREA) as one block,
 *     twice the memory behind the area: address space only;
 *   - its run told whole by WrpQueryMem, and bounded to a ULONG by
 *     DosQueryMem;
 *   - pages committed at both ends and across the block's 4 GB mark,
 *     written and read back, and taken by another call as a buffer;
 *   - committing all of it refused (no memory for it), as are sizes no
 *     area holds, 4 GB below 4 GB, a range past the block and
 *     one place for the size and the address;
 *   - a free stretch told up to the next block;
 *   - a second block of 8 GB beside it; small blocks at each place
 *     DosAllocMem has; everything freed with DosFreeMem.
 * Run with "commit" or "touch": more memory behind the area, as the host's
 * setting allows (round thirty-nine; see run_commit and run_touch).
 * Run with "buffers": calls given more than 1 MB of the area at once, read
 * and written where it lies (round forty-two; see run_buffers).
 * Without memory past 4 GB (the host gave none) it prints "skipped".
 * Each check prints an ok / FAIL line through DosWrite, then "done N/M". */
#define INCL_DOS
#define INCL_DOSERRORS
#include <os2.h>
#include <string.h>

#define GB       0x40000000ULL
#define PAGE     0x1000ULL
#define AREA     0x8000000000ULL    /* the reservation area's start, 512 GB */
#define RW       (PAG_READ | PAG_WRITE)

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
    say("we_big_test: ");
    say(what);
    say(ok ? ": ok\n" : ": FAIL\n");
}

/* WrpAllocMem of cb bytes: its result, the block in *out and the size
 * given in *given. */
static APIRET alloc(ULONGLONG cb, ULONG flag, char **out, ULONGLONG *given)
{
    PVOID p = NULL;
    APIRET rc = WrpAllocMem(&p, &cb, flag);
    *out = p;
    *given = cb;
    return rc;
}

static APIRET set(char *pb, ULONGLONG cb, ULONG flag)
{
    return WrpSetMem(pb, &cb, flag);
}

/* WrpQueryMem at pb for at most cb bytes: the run's size (0 on an error)
 * and its flags in *flags. */
static ULONGLONG query(char *pb, ULONGLONG cb, ULONG *flags)
{
    *flags = 0;
    return WrpQueryMem(pb, &cb, flags) == NO_ERROR ? cb : 0;
}

/* Run with "commit": how many gigabytes of the area can be committed at a
 * time, the host's setting (WARPINE_HIGH_MEMORY_FRAMES, ADR-0210 addendum
 * 2026-12-22). Nothing is touched. */
static int run_commit(void)
{
    char *big, line[] = "we_big_test: commits 00 GB\n";
    ULONGLONG given;
    int n = 0;
    if (alloc(60 * GB, RW | WRP_OBJ_AREA, &big, &given) == NO_ERROR)
        while (n < 60 && set(big + n * GB, GB, PAG_COMMIT | RW) == NO_ERROR) n++;
    line[21] = (char)('0' + n / 10);
    line[22] = (char)('0' + n % 10);
    say(line);
    return 0;
}

/* Run with "touch": more memory in use at once than the first 3 GB behind
 * the area. The first 3 GB are filled by DosRead, a megabyte a call (each
 * page the program touches first is a trip out of the machine), the 64 MB
 * after them by the program's own touches, which lie in the memory added
 * for them; every page is numbered, then every page read back; a buffer
 * over the place where the one ends and the other begins is written to a
 * file and read back by calls. That place is a megabyte before 3 GB, as
 * pages take memory in the order they are touched and the megabyte the
 * file is made from came first; it lies in the middle of the buffer's
 * first megabyte, which is what a call reads at once. */
#define TOUCHED  (3 * GB + 64 * 0x100000ULL)
static int run_touch(void)
{
    char *big, *copy;
    ULONGLONG given, at, wrong = 0;
    ULONG n, done = 0, action;
    HFILE hf;
    const ULONG span = 2 * 0x100000;
    char *seam;
    const ULONG step = 0x100000;
    int filled = 1;
    APIRET rc = alloc(5 * GB, PAG_COMMIT | RW | WRP_OBJ_AREA, &big, &given);
    check("5 GB committed at once", rc == NO_ERROR);
    if (rc != NO_ERROR) return 1;
    copy = big + 4 * GB;
    memset(copy, 0x5A, step);
    rc = DosOpen("C:\\WEFILL.DAT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                 OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL);
    filled = rc == NO_ERROR && DosWrite(hf, copy, step, &n) == NO_ERROR && n == step;
    for (at = 0; filled && at < 3 * GB; at += step)
        filled = DosSetFilePtr(hf, 0, FILE_BEGIN, &n) == NO_ERROR && DosRead(hf, big + at, step, &n) == NO_ERROR && n == step;
    DosClose(hf);
    DosDelete("C:\\WEFILL.DAT");
    check("3 GB filled by DosRead", filled);
    for (at = 0; at < TOUCHED; at += PAGE) *(ULONGLONG *)(big + at) = at + 1;
    for (at = 0; at < TOUCHED; at += PAGE)
        if (*(ULONGLONG *)(big + at) != at + 1 || *(ULONGLONG *)(big + at + PAGE - 8) != (at < 3 * GB ? 0x5A5A5A5A5A5A5A5AULL : 0)) wrong++;
    check("every page of 3 GB and 64 MB numbered and read back", wrong == 0);
    seam = big + 3 * GB - step - step / 2;
    rc = DosOpen("C:\\WESEAM.DAT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                 OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL);
    check("a call reads a buffer over the 3 GB mark", rc == NO_ERROR && DosWrite(hf, seam, span, &n) == NO_ERROR && n == span);
    DosSetFilePtr(hf, 0, FILE_BEGIN, &n);
    check("... and one writes it past there", DosRead(hf, copy, span, &done) == NO_ERROR && done == span
          && memcmp(copy, seam, span) == 0);
    DosClose(hf);
    DosDelete("C:\\WESEAM.DAT");
    check("freed, and committed again: zero", DosFreeMem(big) == NO_ERROR
          && alloc(5 * GB, PAG_COMMIT | RW | WRP_OBJ_AREA, &big, &given) == NO_ERROR
          && *(ULONGLONG *)big == 0 && *(ULONGLONG *)(big + 3 * GB) == 0 && DosFreeMem(big) == NO_ERROR);
    say(passed == total ? "we_big_test: touched, all ok\n" : "we_big_test: touched, some failed\n");
    return passed == total ? 0 : 1;
}

/* Run with "buffers": each buffer lies in the area (WRP_OBJ_AREA). A copy
 * below 4 GB held 1 MB at most, so a longer one failed the call. */
#define MB       0x100000UL
#define PIPE     "\\PIPE\\WEBIG"

static char *area(ULONG cb)
{
    PVOID p = NULL;
    return DosAllocMem(&p, cb, PAG_COMMIT | RW | WRP_OBJ_AREA) == NO_ERROR ? p : NULL;
}

/* Bytes that repeat at no power of two, from a seed. */
static void fill(char *p, ULONG cb, ULONG seed)
{
    ULONG i;
    for (i = 0; i < cb; i++) p[i] = (char)((i + seed) % 251);
}

static int filled(const char *p, ULONG cb, ULONG seed)
{
    ULONG i;
    for (i = 0; i < cb; i++) if (p[i] != (char)((i + seed) % 251)) return 0;
    return 1;
}

struct server { HPIPE pipe; char *room; int ok; };

/* The pipe's other end: takes one message of 1 MB into a room of 2 MB and
 * answers it, then sends one more. */
static VOID APIENTRY serve(ULONG_PTR arg)
{
    struct server *s = (struct server *)arg;
    ULONG n = 0;
    s->ok = DosConnectNPipe(s->pipe) == NO_ERROR
        && DosRead(s->pipe, s->room, 2 * MB, &n) == NO_ERROR && n == MB && filled(s->room, MB, 1);
    fill(s->room, MB, 2);
    s->ok = DosWrite(s->pipe, s->room, MB, &n) == NO_ERROR && n == MB && s->ok;
    fill(s->room, MB, 3);
    s->ok = DosWrite(s->pipe, s->room, MB, &n) == NO_ERROR && n == MB && s->ok;
}

static void buffers_pipe(void)
{
    struct server s = { 0, area(2 * MB), 0 };
    char *ask = area(2 * MB), *room = area(2 * MB);
    HFILE hf = 0;
    ULONG n = 0, action, state = 0;
    AVAILDATA avail;
    TID tid = 0;
    APIRET rc = DosCreateNPipe(PIPE, &s.pipe, NP_ACCESS_DUPLEX, NP_TYPE_MESSAGE | NP_READMODE_MESSAGE | 1, 65536, 65536, 0);
    if (rc != NO_ERROR || !s.room || !ask || !room || DosCreateThread(&tid, serve, (ULONG_PTR)&s, 0, 65536) != NO_ERROR) {
        check("a message pipe and its buffers", 0);
        return;
    }
    do {
        rc = DosOpen(PIPE, &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_OPEN_IF_EXISTS, OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL);
        if (rc == ERROR_PIPE_BUSY) DosSleep(5);
    } while (rc == ERROR_PIPE_BUSY);
    DosSetNPHState(hf, NP_READMODE_MESSAGE);
    fill(ask, 2 * MB, 1);
    rc = DosTransactNPipe(hf, ask, MB, room, 2 * MB, &n);
    check("DosTransactNPipe of 1 MB each way, a room of 2 MB for the answer", rc == NO_ERROR && n == MB && filled(room, MB, 2));
    do {
        rc = DosPeekNPipe(hf, room, 2 * MB, &n, &avail, &state);
        if (rc == NO_ERROR && n < MB) DosSleep(5);
    } while (rc == NO_ERROR && n < MB);
    check("DosPeekNPipe into a room of 2 MB", rc == NO_ERROR && n == MB && filled(room, MB, 3) && state == NP_STATE_CONNECTED);
    memset(room, 0, MB);
    rc = DosRead(hf, room, 1000, &n);
    check("DosRead of a message's first part: ERROR_MORE_DATA, the part given", rc == ERROR_MORE_DATA && n == 1000 && filled(room, 1000, 3) && room[1000] == 0);
    rc = DosRead(hf, room, 2 * MB, &n);
    check("... and the rest", rc == NO_ERROR && n == MB - 1000 && filled(room, MB - 1000, 3 + 1000));
    DosWaitThread(&tid, DCWW_WAIT);
    check("the other end's DosRead and DosWrite", s.ok);
    check("a message over 1 MB, which no pipe takes, refused whole",
          DosWrite(hf, ask, MB + 1, &n) == ERROR_INVALID_PARAMETER
          && DosPeekNPipe(s.pipe, room, 16, &n, &avail, &state) == NO_ERROR && n == 0);
    DosClose(hf);
    DosClose(s.pipe);
    DosFreeMem(s.room);
    DosFreeMem(ask);
    DosFreeMem(room);
}

static HFILE scratch(void)
{
    HFILE hf = 0;
    ULONG action;
    return DosOpen("C:\\WEBUF.DAT", &hf, &action, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                   OPEN_ACCESS_READWRITE | OPEN_SHARE_DENYNONE, NULL) == NO_ERROR ? hf : 0;
}

static void entry(LISTIO *io, HFILE hf, ULONG cmd, LONG offset, char *p, ULONG cb)
{
    memset(io, 0, sizeof *io);
    io->hFile = hf;
    io->CmdFlag = cmd | FILE_BEGIN;
    io->Offset = offset;
    io->pBuffer = p;
    io->NumBytes = cb;
}

/* The list lies in the area as its buffers do. */
static void buffers_file(void)
{
    char *data = area(4 * MB), *room = area(4 * MB);
    LISTIO *io = (LISTIO *)area(PAGE);
    LISTIOL *iol = (LISTIOL *)((char *)io + 1024);
    HFILE hf = scratch();
    ULONG n = 0;
    APIRET rc;
    if (!data || !room || !io || !hf) { check("a file and its buffers", 0); return; }
    fill(data, 3 * MB, 5);
    entry(&io[0], hf, LISTIO_WRITE, 0, data, 3 * MB);
    entry(&io[1], hf, LISTIO_READ, 0, room, 3 * MB);
    rc = DosListIO(LISTIO_ORDERED, 2, io);
    check("DosListIO writes 3 MB and reads them back", rc == NO_ERROR && io[0].Actual == 3 * MB && io[1].Actual == 3 * MB
          && io[0].RetCode == NO_ERROR && io[1].RetCode == NO_ERROR && filled(room, 3 * MB, 5));
    memset(room, 0, 3 * MB);
    entry(&io[0], hf, LISTIO_READ, 0, room, 2 * MB);
    entry(&io[1], hf, LISTIO_READ, MB, room, 10);
    rc = DosListIO(LISTIO_ORDERED, 2, io);
    check("two reads into one buffer: the last wins, the rest is the first's", rc == NO_ERROR && io[0].Actual == 2 * MB && io[1].Actual == 10
          && filled(room, 10, 5 + MB) && filled(room + 10, 2 * MB - 10, 5 + 10));
    memset(iol, 0, sizeof *iol);
    iol->hFile = hf;
    iol->CmdFlag = LISTIO_READ | FILE_BEGIN;
    iol->Offset = MB;
    iol->pBuffer = room;
    iol->NumBytes = 2 * MB;
    rc = DosListIOL(LISTIO_ORDERED, 1, iol);
    check("DosListIOL reads 2 MB", rc == NO_ERROR && iol->Actual == 2 * MB && iol->RetCode == NO_ERROR && filled(room, 2 * MB, 5 + MB));
    DosSetFilePtr(hf, 0, FILE_BEGIN, &n);
    /* In lines that need no breaking. */
    for (n = 0; n < 2 * MB; n++) data[n] = n % 64 == 62 ? '\r' : n % 64 == 63 ? '\n' : (char)('!' + n % 89);
    rc = DosPutMessage(hf, 2 * MB, data);
    DosSetFilePtr(hf, 0, FILE_BEGIN, &n);
    check("DosPutMessage of 2 MB", rc == NO_ERROR && DosRead(hf, room, 2 * MB, &n) == NO_ERROR && n == 2 * MB && memcmp(room, data, 2 * MB) == 0);
    memset(room, 'a', 2 * MB);
    rc = DosMapCase(2 * MB, &(COUNTRYCODE){ 0, 437 }, room);
    for (n = 0; n < 2 * MB && room[n] == 'A'; n++) ;
    check("DosMapCase of 2 MB", rc == NO_ERROR && n == 2 * MB);
    DosClose(hf);
    DosDelete("C:\\WEBUF.DAT");
    DosFreeMem(io);
    DosFreeMem(data);
    DosFreeMem(room);
}

/* Rooms of 2 MB for answers that are far shorter: a program may state as
 * much room as it has. */
static void buffers_rooms(void)
{
    char *room = area(2 * MB), *data = area(2 * MB);
    FILEFINDBUF3 *found = (FILEFINDBUF3 *)room;
    FILESTATUS3 *info = (FILESTATUS3 *)room;
    HDIR hdir = HDIR_CREATE;
    HFILE hf = scratch();
    ULONG n = 1, got = 0;
    SWCNTRL sw;
    HSWITCH hsw;
    APIRET rc;
    if (!room || !data || !hf) { check("rooms for answers", 0); return; }
    DosWrite(hf, data, 10, &got);
    DosClose(hf);
    rc = DosFindFirst("C:\\WEBUF.DAT", &hdir, FILE_NORMAL, found, 2 * MB, &n, FIL_STANDARD);
    check("DosFindFirst into a room of 2 MB", rc == NO_ERROR && n == 1 && found->cbFile == 10 && strcmp(found->achName, "WEBUF.DAT") == 0);
    n = 1;
    check("DosFindNext into it: no more files", DosFindNext(hdir, found, 2 * MB, &n) == ERROR_NO_MORE_FILES);
    DosFindClose(hdir);
    memset(room, 0, 256);
    rc = DosQueryPathInfo("C:\\WEBUF.DAT", FIL_STANDARD, info, 2 * MB);
    check("DosQueryPathInfo into it", rc == NO_ERROR && info->cbFile == 10);
    rc = DosSearchPath(0, "C:\\", "WEBUF.DAT", (PBYTE)room, 2 * MB);
    check("DosSearchPath into it", rc == NO_ERROR && strcmp(room, "C:\\WEBUF.DAT") == 0);
    DosDelete("C:\\WEBUF.DAT");
    fill(data, 60000, 9);
    check("PrfWriteProfileData of 60000 bytes", PrfWriteProfileData(HINI_USERPROFILE, "WeBig", "Data", data, 60000));
    check("... of more than a profile holds: refused", !PrfWriteProfileData(HINI_USERPROFILE, "WeBig", "Long", data, 2 * MB));
    n = 2 * MB;
    memset(room, 0, 60000);
    check("PrfQueryProfileData into a room of 2 MB", PrfQueryProfileData(HINI_USERPROFILE, "WeBig", "Data", room, &n) && n == 60000 && filled(room, 60000, 9));
    n = PrfQueryProfileString(HINI_USERPROFILE, "WeBig", "None", "the default", room, 2 * MB);
    check("PrfQueryProfileString into it", n == 12 && strcmp(room, "the default") == 0);
    PrfWriteProfileData(HINI_USERPROFILE, "WeBig", NULL, NULL, 0);
    /* A program with no entry in the task list has no title. */
    memset(&sw, 0, sizeof sw);
    strcpy(sw.szSwtitle, "Large rooms");
    sw.uchVisibility = SWL_VISIBLE;
    hsw = WinAddSwitchEntry(&sw);
    memset(room, 0, 256);
    check("WinQueryTaskTitle into it", hsw != 0 && WinQueryTaskTitle(0, room, 2 * MB) == 0 && strcmp(room, "Large rooms") == 0);
    WinRemoveSwitchEntry(hsw);
    DosFreeMem(room);
    DosFreeMem(data);
}

static int run_buffers(void)
{
    char *probe = area(PAGE);
    if (!probe) { say("we_big_test: skipped: no memory past 4 GB\n"); return 0; }
    DosFreeMem(probe);
    buffers_pipe();
    buffers_file();
    buffers_rooms();
    say(passed == total ? "we_big_test: buffers, all ok\n" : "we_big_test: buffers, some failed\n");
    return passed == total ? 0 : 1;
}

int main(int argc, char **argv)
{
    char *big, *second, *small, *p;
    ULONGLONG given, cb;
    ULONG flags, cb32, n;
    APIRET rc;

    if (argc > 1 && strcmp(argv[1], "commit") == 0) return run_commit();
    if (argc > 1 && strcmp(argv[1], "touch") == 0) return run_touch();
    if (argc > 1 && strcmp(argv[1], "buffers") == 0) return run_buffers();
    check("a ULONGLONG is 8 bytes, a ULONG 4", sizeof(ULONGLONG) == 8 && sizeof(ULONG) == 4);
    rc = alloc(PAGE, RW | WRP_OBJ_AREA, &small, &given);
    if (rc == ERROR_NOT_ENOUGH_MEMORY) {
        say("we_big_test: skipped: no memory past 4 GB\n");
        say("we_big_test: done 01/01\n");
        return 0;
    }
    check("WrpAllocMem of a page in the area", rc == NO_ERROR && (ULONGLONG)small >= AREA && given == PAGE);
    DosFreeMem(small);

    /* 6 GB and a byte: one block, its size in whole pages. */
    rc = alloc(6 * GB + 1, RW | WRP_OBJ_AREA, &big, &given);
    check("WrpAllocMem reserves 6 GB as one block in the area", rc == NO_ERROR && (ULONGLONG)big >= AREA);
    check("... the size given, in whole pages, written back", given == 6 * GB + PAGE);
    if (rc != NO_ERROR) { say("we_big_test: done 00/01\n"); return 1; }
    check("WrpQueryMem tells its run whole: more than a ULONG holds",
          query(big, ~0ULL, &flags) == 6 * GB + PAGE && flags == (RW | PAG_BASE));
    check("... and no more than was asked about", query(big, 5 * GB, &flags) == 5 * GB);
    cb32 = 0xFFFFFFFF;
    rc = DosQueryMem(big, &cb32, &flags);
    check("DosQueryMem of it: bounded by its ULONG, to whole pages", rc == NO_ERROR && cb32 == 0xFFFFF000 && flags == (RW | PAG_BASE));

    check("committing all 6 GB at once: no memory for it", set(big, 6 * GB + PAGE, PAG_COMMIT | RW) == ERROR_NOT_ENOUGH_MEMORY);

    /* Pages at both ends, and two across the block's 4 GB mark. */
    check("WrpSetMem commits its first page and its last, 6 GB apart",
          set(big, PAGE, PAG_COMMIT | RW) == NO_ERROR && set(big + 6 * GB, PAGE, PAG_COMMIT | RW) == NO_ERROR);
    check("DosSetMem commits two pages across its 4 GB mark", DosSetMem(big + 4 * GB - PAGE, 2 * PAGE, PAG_COMMIT | RW) == NO_ERROR);
    strcpy(big, "first");
    strcpy(big + 6 * GB + PAGE - 8, "last");
    memset(big + 4 * GB - 16, 0x5A, 32);
    check("each written and read back where it is",
          strcmp(big, "first") == 0 && strcmp(big + 6 * GB + PAGE - 8, "last") == 0
          && (unsigned char)big[4 * GB - 16] == 0x5A && (unsigned char)big[4 * GB + 15] == 0x5A && big[4 * GB + 16] == 0);
    p = big + 6 * GB;
    rc = DosQuerySysInfo(QSV_PAGE_SIZE, QSV_PAGE_SIZE, p, sizeof(ULONG));
    check("another call takes a buffer 6 GB into the block", rc == NO_ERROR && *(ULONG *)p == 4096);
    rc = DosWrite(1, big + 6 * GB + PAGE - 8, 0, &n);
    check("DosWrite from there", rc == NO_ERROR);
    check("the runs between: committed, then reserved up to the 4 GB mark",
          query(big, ~0ULL, &flags) == PAGE && flags == (PAG_COMMIT | RW | PAG_BASE)
          && query(big + PAGE, ~0ULL, &flags) == 4 * GB - 2 * PAGE && flags == RW);
    check("... a reserved run of nearly 2 GB after it", query(big + 4 * GB + PAGE, ~0ULL, &flags) == 2 * GB - PAGE && flags == RW);

    /* What cannot be given. */
    check("a size past the block's end: refused, committing or not",
          set(big, 7 * GB, PAG_DECOMMIT) == ERROR_CROSSES_OBJECT_BOUNDARY && set(big, 7 * GB, PAG_COMMIT | RW) == ERROR_CROSSES_OBJECT_BOUNDARY
          && set(big, ~0ULL, PAG_COMMIT | RW) == ERROR_CROSSES_OBJECT_BOUNDARY);
    check("a size of 0", set(big, 0, PAG_COMMIT | RW) == ERROR_INVALID_PARAMETER && query(big, 0, &flags) == 0);
    {
        /* The size's place and the block's are both written: one place
         * for both is refused, and no block is made. */
        ULONGLONG both = PAGE;
        check("one place for the size and the block's address", WrpAllocMem((PPVOID)&both, &both, RW | WRP_OBJ_AREA) == ERROR_INVALID_PARAMETER && both == PAGE);
    }
    check("a size no area holds", alloc(~0ULL, RW | WRP_OBJ_AREA, &p, &given) == ERROR_NOT_ENOUGH_MEMORY && p == NULL && given == ~0ULL);
    check("4 GB below 4 GB, or tiled: no room",
          alloc(4 * GB, RW, &p, &given) == ERROR_NOT_ENOUGH_MEMORY && alloc(4 * GB, RW | OBJ_ANY | OBJ_TILE, &p, &given) == ERROR_NOT_ENOUGH_MEMORY);
    rc = alloc(4 * GB, RW | OBJ_ANY, &p, &given);
    check("4 GB with OBJ_ANY: the area, as the pool has no room",
          rc == NO_ERROR && (ULONGLONG)p >= AREA && given == 4 * GB && DosFreeMem(p) == NO_ERROR);
    check("6 GB committed at once: no memory for it", alloc(6 * GB, PAG_COMMIT | RW | WRP_OBJ_AREA, &p, &given) == ERROR_NOT_ENOUGH_MEMORY);

    /* A second block beside the first. */
    rc = alloc(8 * GB, RW | WRP_OBJ_AREA, &second, &given);
    check("a second block of 8 GB, clear of the first",
          rc == NO_ERROR && given == 8 * GB && (second >= big + 6 * GB + PAGE || second + 8 * GB <= big));
    if (rc == NO_ERROR) {
        check("... its last page committed and written", set(second + 8 * GB - PAGE, PAGE, PAG_COMMIT | RW) == NO_ERROR
              && (second[8 * GB - 1] = 7) == 7 && strcmp(big, "first") == 0);
        check("DosFreeMem of it", DosFreeMem(second) == NO_ERROR);
    }

    /* The other places, as DosAllocMem has them. */
    rc = alloc(3 * PAGE - 1, RW | PAG_COMMIT, &small, &given);
    check("WrpAllocMem without a place: below 4 GB", rc == NO_ERROR && (ULONGLONG)small < 4 * GB && given == 3 * PAGE);
    cb = query(small, ~0ULL, &flags);
    check("WrpQueryMem and WrpSetMem of it", cb == 3 * PAGE && flags == (PAG_COMMIT | RW | PAG_BASE)
          && set(small, PAGE, PAG_READ) == NO_ERROR && query(small, ~0ULL, &flags) == PAGE && flags == (PAG_COMMIT | PAG_READ | PAG_BASE));
    DosFreeMem(small);
    rc = alloc(PAGE, RW | PAG_COMMIT | OBJ_ANY, &small, &given);
    check("WrpAllocMem with OBJ_ANY: the pool, past 4 GB and below the area",
          rc == NO_ERROR && (ULONGLONG)small >= 4 * GB && (ULONGLONG)small < AREA && query(small, PAGE, &flags) == PAGE);
    DosFreeMem(small);

    /* Decommitted and freed. */
    check("DosSetMem decommits the last page: reserved again",
          DosSetMem(big + 6 * GB, PAGE, PAG_DECOMMIT) == NO_ERROR && query(big + 6 * GB, ~0ULL, &flags) == PAGE && flags == RW);
    check("DosFreeMem of the 6 GB block", DosFreeMem(big) == NO_ERROR);
    check("... free memory afterwards, and not freed twice",
          query(big, PAGE, &flags) == PAGE && flags == PAG_FREE && DosFreeMem(big) == ERROR_INVALID_ADDRESS);
    {
        /* A free stretch is told up to the next block. */
        char *a = NULL, *b = NULL, *c = NULL;
        ULONGLONG run;
        rc = alloc(5 * GB, RW | WRP_OBJ_AREA, &a, &given);
        rc = rc ? rc : alloc(5 * GB, RW | WRP_OBJ_AREA, &b, &given);
        rc = rc ? rc : alloc(PAGE, RW | WRP_OBJ_AREA, &c, &given);
        rc = rc ? rc : DosFreeMem(b);
        run = rc == NO_ERROR ? query(b, ~0ULL, &flags) : 0;
        check("a freed stretch of 5 GB between two blocks: free up to the next one",
              rc == NO_ERROR && flags == PAG_FREE && (c > b ? run == (ULONGLONG)(c - b) : run >= 5 * GB));
        if (a) DosFreeMem(a);
        if (c) DosFreeMem(c);
    }
    {
        char line[48] = "we_big_test: done ";
        char *q = line + strlen(line);
        *q++ = (char)('0' + passed / 10); *q++ = (char)('0' + passed % 10); *q++ = '/';
        *q++ = (char)('0' + total / 10); *q++ = (char)('0' + total % 10); *q++ = '\n'; *q = 0;
        say(line);
    }
    return passed == total ? 0 : 1;
}
