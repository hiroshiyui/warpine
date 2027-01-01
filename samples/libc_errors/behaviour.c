/* SPDX-License-Identifier: GPL-3.0-or-later */
/* behaviour.c - what the library does around its errors: a stream goes on
 * after one, sizes and positions past 4 GB, threads that share a stream. */
#include <limits.h>
#include <locale.h>
#include <stdint.h>
#include <string.h>
#include <time.h>
#include "libc_errors.h"

/* The C++ ABI's: the objects of one module destroyed. */
void __cxa_finalize(void *dso);

#define THREADS 4
#define LINES   300
#define SHARED  "C:\\LIBCERR3.TXT"

static void after_an_error(void)
{
    char buf[100];
    HFILE hf;
    ULONG action;
    /* The second half of a line is locked by another handle. */
    FILELOCK none = { 0, 0 }, rest = { 1032, 1024 };
    text_file(2048);
    DosOpen(TEXT_FILE, &hf, &action, 0, 0, OPEN_ACTION_OPEN_IF_EXISTS, OPEN_SHARE_DENYNONE | OPEN_ACCESS_READWRITE, NULL);
    DosSetFileLocks(hf, &none, &rest, 0, 0);
    FILE *f = fopen(TEXT_FILE, "r+");
    /* Read up to the lock, so that the next read is the one that fails. */
    holds("what is before the lock", fseek(f, 1024, SEEK_SET) == 0);
    int pushed = ungetc('<', f);
    errno = 0;
    holds("fgets gives no part of a line an error ended", pushed == '<' && !fgets(buf, sizeof buf, f) && errno == EACCES && ferror(f));
    DosSetFileLocks(hf, &rest, &none, 0, 0);
    DosClose(hf);
    fseek(f, 0, SEEK_SET);
    holds("the error stays until clearerr", ferror(f) != 0);
    holds("printf tells of its own errors only", fprintf(f, "%s", "0123") == 4);
    clearerr(f);
    fseek(f, -3, SEEK_END);
    holds("fgets gives the last bytes without a new line", fgets(buf, sizeof buf, f) && strlen(buf) == 3);
    holds("then the end", !fgets(buf, sizeof buf, f) && feof(f) && !ferror(f));
    /* The file grows, and the end stays until the program asks again. */
    FILE *more = fopen(TEXT_FILE, "a");
    fputs("more\n", more);
    fclose(more);
    holds("the end stays", fgetc(f) == EOF);
    clearerr(f);
    holds("until clearerr", fgetc(f) == 'm');
    fclose(f);
    f = fopen(TEXT_FILE, "r");
    holds("fgets with room for nothing but the end", fgets(buf, 1, f) && buf[0] == '\0' && fgetc(f) == '0');
    fseek(f, 20, SEEK_SET);
    fgetc(f);
    ungetc('u', f);
    holds("a failed fseek keeps the position", fseek(f, -100, SEEK_CUR) == -1 && ftell(f) == 20 && fgetc(f) == 'u');
    fclose(f);
}

static void texts(void)
{
    static const int all[] = { EPERM, ENOENT, EINTR, EIO, ENOEXEC, EBADF, EAGAIN, ENOMEM, EACCES, EBUSY, EEXIST, EXDEV, ENOTDIR, EISDIR,
                               EINVAL, EMFILE, ENOSPC, ESPIPE, EROFS, EPIPE, EDOM, ERANGE, ENAMETOOLONG, EOVERFLOW };
    int named = 1;
    for (size_t k = 0; k < sizeof all / sizeof *all; k++) named = named && strcmp(strerror(all[k]), strerror(-1)) != 0;
    holds("strerror names each of the library's errors", named);
}

static void in_a_language(void)
{
    char buf[40];
    time_t now = 0;
    holds("the language", setlocale(LC_TIME, "de_DE") != NULL);
    errno = 0;
    holds("strftime in a language, with room", strftime(buf, sizeof buf, "%B", gmtime(&now)) == 6 && strcmp(buf, "Januar") == 0 && errno == 0);
    holds("strftime in a language, without", strftime(buf, 4, "%B", gmtime(&now)) == 0 && errno == ERANGE);
    errno = 0;
    holds("strftime in a language, of no bytes", strftime(buf, 0, "%B", gmtime(&now)) == 0 && errno == ERANGE);
    errno = 0;
    holds("strftime of nothing", strftime(buf, sizeof buf, "", gmtime(&now)) == 0 && errno == 0);
    setlocale(LC_TIME, "C");
}

static void printing(void)
{
    char buf[40];
    /* (Not seen through by the compiler, which warns of them.) */
    volatile int least = INT_MIN;
    static const char *volatile widest = "%2147483647s", *volatile past = "%.99999999999s", *volatile zeros = "%.2147483640d";
    holds("a width as large as an int", snprintf(NULL, 0, widest, "") == INT_MAX);
    holds("a width of INT_MIN", snprintf(buf, sizeof buf, "%*d", least, 1) < 0);
    holds("a precision past an int", snprintf(buf, sizeof buf, past, "all") == 3 && strcmp(buf, "all") == 0);
    holds("many zeros", snprintf(buf, sizeof buf, zeros, 7) == 2147483640 && buf[0] == '0');
}

static void destroyed(void *at) { *(int *)at += 1; }

static void much(void)
{
    static int count;
#if SIZE_MAX > 0xFFFFFFFF
    const size_t size = (4UL << 30) + (64UL << 20) + 3, zeros = (4UL << 30) + 16;
    char *p = malloc(size), *q;
    /* More than Warpine gives a program, unless it is asked to
     * (WARPINE_HIGH_MEMORY_FRAMES) and the computer has it. */
    if (!p) say("%s malloc of 4 GB and more: errno %d\n", errno == ENOMEM ? "skip" : "FAIL", errno);
    else {
        p[0] = 'a';
        p[size - 1] = 'z';
        holds("malloc of 4 GB and more, whose ends are its own", p[0] == 'a' && p[size - 1] == 'z' && p[4UL << 30] == 0);
        q = realloc(p, size + 1);
        holds("realloc within its last page", q == p);
        FILE *nul = fopen("NUL", "w");
        holds("fwrite of 4 GB and 16 bytes", nul && fwrite(p + 4096, 1, zeros, nul) == zeros);
        if (nul) fclose(nul);
        free(p);
    }
    FILE *f = fopen(TEXT_FILE, "w+");
    holds("fseek to 5 GB", fseek(f, 5L << 30, SEEK_SET) == 0 && ftell(f) == 5L << 30);
    holds("and a byte there", fputc('x', f) == 'x' && fseek(f, -1, SEEK_END) == 0 && ftell(f) == 5L << 30 && fgetc(f) == 'x');
    fclose(f);
#endif
    int ok = 1;
    for (int i = 0; i < 1000; i++) ok &= __cxa_atexit(destroyed, &count, &count) == 0;
    __cxa_finalize(&count);
    holds("1000 objects to destroy", ok && count == 1000);
}

/* The thread's lines, each of one letter and written in parts. */
static FILE *shared;

static VOID APIENTRY writer(ULONG_PTR which)
{
    char line[200];
    memset(line, (int)('a' + which), sizeof line - 1);
    line[sizeof line - 1] = '\0';
    /* 300 characters: more than printf gathers for a write. */
    for (int i = 0; i < LINES; i++) fprintf(shared, "%s%.101s\n", line, line);
}

static volatile int seen[256];

static VOID APIENTRY reader(ULONG_PTR which)
{
    (void)which;
    for (int c; (c = fgetc(shared)) != EOF; ) __atomic_fetch_add(&seen[c], 1, __ATOMIC_RELAXED);
}

static void all_threads(PFNTHREAD routine)
{
    TID tid[THREADS];
    int started = 1;
    for (int i = 0; i < THREADS; i++) started &= DosCreateThread(&tid[i], routine, (ULONG_PTR)i, CREATE_READY, 65536) == NO_ERROR;
    holds("the threads", started);
    for (int i = 0; i < THREADS; i++) DosWaitThread(&tid[i], DCWW_WAIT);
}

static void threads(void)
{
    char line[400];
    shared = fopen(SHARED, "w");
    all_threads(writer);
    fclose(shared);
    shared = fopen(SHARED, "r");
    int lines = 0, whole = 1;
    while (fgets(line, sizeof line, shared)) {
        lines++;
        whole &= strlen(line) == 301 && strspn(line, (char[]){ line[0], '\0' }) == 300;
    }
    holds("each printf's text stays together", lines == THREADS * LINES && whole);
    rewind(shared);
    all_threads(reader);
    int right = seen['\n'] == THREADS * LINES;
    for (int i = 0; i < THREADS; i++) right &= seen['a' + i] == 300 * LINES;
    holds("each byte is read once", right);
    fclose(shared);
    remove(SHARED);
}

/* A thread that waits for a byte of stdin, which is a pipe. */
static VOID APIENTRY waits(ULONG_PTR arg)
{
    (void)arg;
    getchar();
}

static TID waiting_thread(HFILE *write_end)
{
    HFILE in, zero = 0;
    TID tid = 0;
    holds("a pipe as stdin", DosCreatePipe(&in, write_end, 512) == NO_ERROR && DosDupHandle(in, &zero) == NO_ERROR);
    DosClose(in);
    holds("a thread that waits in a stream", DosCreateThread(&tid, waits, 0, CREATE_READY, 65536) == NO_ERROR);
    DosSleep(100);
    return tid;
}

/* A critical section stops a thread that has a stream: who wants the stream
 * in the section lets it finish, and is in the section again afterwards. */
static void in_a_section(void)
{
    HFILE end;
    ULONG done;
    TID tid = waiting_thread(&end);
    DosEnterCritSec();
    DosEnterCritSec();
    DosWrite(end, "ab", 2, &done);
    int c = getchar();
    APIRET first = DosExitCritSec(), second = DosExitCritSec(), third = DosExitCritSec();
    holds("a stream that a thread has whom a critical section stops", c == 'b');
    holds("and the section goes on", first == NO_ERROR && second == NO_ERROR && third == ERROR_CRITSEC_UNDERFLOW);
    DosWaitThread(&tid, DCWW_WAIT);
    DosClose(end);
}

/* A stream whose thread was killed in it is free again. */
static void killed(void)
{
    HFILE end;
    ULONG done;
    TID tid = waiting_thread(&end);
    DosKillThread(tid);
    DosWaitThread(&tid, DCWW_WAIT);
    DosWrite(end, "k", 1, &done);
    holds("a stream after its thread was killed", getchar() == 'k');
    DosClose(end);
}

static void only_written(void)
{
    char text[8] = "";
    FILE *f = fopen(TEXT_FILE, "w");
    fputs("abc", f);
    holds("ungetc to a stream to write", ungetc('x', f) == EOF);
    fputs("d", f);
    fclose(f);
    f = fopen(TEXT_FILE, "r");
    holds("and what is written is whole", fgets(text, sizeof text, f) && strcmp(text, "abcd") == 0);
    fclose(f);
}

static VOID APIENTRY last(ULONG reason)
{
    (void)reason;
    clearerr(stdin);
    holds("the exit list has the stream of a stopped thread", !feof(stdin));
    DosExitList(EXLST_EXIT, NULL);
}

static VOID APIENTRY opens_and_closes(ULONG_PTR arg)
{
    (void)arg;
    for (;;) { FILE *f = tmpfile(); if (f) fclose(f); }
}

void ending(void)
{
    HFILE end;
    TID tid;
    waiting_thread(&end);
    DosExitList(EXLST_ADD, last);
    for (int i = 0; i < THREADS; i++) DosCreateThread(&tid, opens_and_closes, 0, CREATE_READY, 65536);
    DosSleep(50);
}

void behaviour(void)
{
    after_an_error();
    texts();
    in_a_language();
    printing();
    much();
    threads();
    only_written();
    in_a_section();
    killed();
}
