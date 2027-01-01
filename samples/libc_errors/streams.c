/* SPDX-License-Identifier: GPL-3.0-or-later */
/* streams.c - the errors of <stdio.h>. */
#include <limits.h>
#include <stdint.h>
#include <string.h>
#include <math.h>
#include "libc_errors.h"

#define NO_FILE   "C:\\LIBCERR.NO"
#define NO_FOLDER "C:\\NOFOLDER\\X"
#define NEW_NAME  "C:\\LIBCERR2.TXT"
#define FOLDER    "C:\\LIBCERR.DIR"
#define BAD_SIGN  "C:\\LIBC?ERR"

static char long_name[300];

static void opening(void)
{
    FILE *f, *all[FOPEN_MAX];
    int n = 0;
    E(fopen, EINVAL, "no such mode", !fopen(TEXT_FILE, "q"));
    E(fopen, EINVAL, "a sign no name has", !fopen(BAD_SIGN, "w"));
    E(fopen, ENOENT, "a file that is not there", !fopen(NO_FILE, "r"));
    E(fopen, ENOENT, "a folder that is not there", !fopen(NO_FOLDER, "w"));
    E(fopen, EACCES, "a folder", !fopen(FOLDER, "r"));
    E(fopen, EEXIST, "a new file, which is there", !fopen(TEXT_FILE, "wx"));
    E(fopen, ENAMETOOLONG, "a name of 290 bytes", !fopen(long_name, "r"));
    while (n < FOPEN_MAX && (all[n] = fopen(TEXT_FILE, "r"))) n++;
    E(fopen, EMFILE, "a 33rd stream", !fopen(TEXT_FILE, "r"));
    E(tmpfile, EMFILE, "a 33rd stream", !tmpfile());
    while (n) fclose(all[--n]);

    f = fopen(TEXT_FILE, "r");
    E(freopen, ENOENT, "a file that is not there", !freopen(NO_FILE, "r", f));
    f = fopen(TEXT_FILE, "r");
    E(freopen, EBADF, "a file opened to read, to write", !freopen(NULL, "w", f));
}

static int vf(FILE *f, const char *fmt, ...) { va_list ap; va_start(ap, fmt); int n = vfprintf(f, fmt, ap); va_end(ap); return n; }
static int vp(const char *fmt, ...) { va_list ap; va_start(ap, fmt); int n = vprintf(fmt, ap); va_end(ap); return n; }

static void reading(void)
{
    char buf[40];
    int n;
    FILE *out = fopen(NEW_NAME, "w"), *f;
    E(fgetc, EBADF, "a stream to write", fgetc(out) == EOF && ferror(out));
    E(getc, EBADF, "a stream to write", getc(out) == EOF);
    E(fread, EBADF, "a stream to write", fread(buf, 1, 4, out) == 0);
    E(fgets, EBADF, "a stream to write", !fgets(buf, sizeof buf, out));
    E(fscanf, EBADF, "a stream to write", fscanf(out, "%d", &n) == EOF);
    fclose(out);

    /* Half of the file is locked by another handle of it. */
    HFILE hf;
    ULONG action;
    FILELOCK none = { 0, 0 }, half = { 1024, 1024 };
    DosOpen(TEXT_FILE, &hf, &action, 0, 0, OPEN_ACTION_OPEN_IF_EXISTS, OPEN_SHARE_DENYNONE | OPEN_ACCESS_READWRITE, NULL);
    holds("the lock", DosSetFileLocks(hf, &none, &half, 0, 0) == NO_ERROR);
    f = fopen(TEXT_FILE, "r+");
    fseek(f, 1024, SEEK_SET);
    E(fgetc, EACCES, "bytes another handle has locked", fgetc(f) == EOF);
    E(getc, EACCES, "bytes another handle has locked", getc(f) == EOF);
    E(fwrite, EACCES, "bytes another handle has locked", fwrite("x", 1, 1, f) == 0 && ferror(f));
    E(fputc, EACCES, "bytes another handle has locked", fputc('x', f) == EOF);
    E(putc, EACCES, "bytes another handle has locked", putc('x', f) == EOF);
    E(fputs, EACCES, "bytes another handle has locked", fputs("x", f) == EOF);
    E(fprintf, EACCES, "bytes another handle has locked", fprintf(f, "x") < 0);
    E(vfprintf, EACCES, "bytes another handle has locked", vf(f, "x") < 0);
    /* The file as stdout. */
    HFILE writes, one = 1, kept = (HFILE)-1;
    LONGLONG at;
    DosDupHandle(1, &kept);
    DosOpen(TEXT_FILE, &writes, &action, 0, 0, OPEN_ACTION_OPEN_IF_EXISTS, OPEN_SHARE_DENYNONE | OPEN_ACCESS_WRITEONLY, NULL);
    DosSetFilePtrL(writes, 1024, FILE_BEGIN, &at);
    holds("the file as stdout", DosDupHandle(writes, &one) == NO_ERROR);
    E(putchar, EACCES, "bytes another handle has locked", putchar('x') == EOF);
    E(puts, EACCES, "bytes another handle has locked", puts("x") == EOF);
    E(printf, EACCES, "bytes another handle has locked", printf("x") < 0);
    E(vprintf, EACCES, "bytes another handle has locked", vp("x") < 0);
    DosDupHandle(kept, &one);
    DosClose(kept);
    DosClose(writes);
    clearerr(stdout);
    DosSetFileLocks(hf, &half, &none, 0, 0);
    DosClose(hf);
    E(fread, EOVERFLOW, "more than memory can hold", fread(buf, SIZE_MAX / 2, 3, f) == 0 && ferror(f));
    E(fgets, EINVAL, "a buffer of no bytes", !fgets(buf, 0, f));
    fclose(f);

    holds("stdin is another file", freopen(NEW_NAME, "w", stdin) == stdin);
    E(getchar, EBADF, "a stream to write", getchar() == EOF);
    E(scanf, EBADF, "a stream to write", scanf("%d", &n) == EOF);
    E(fclose, EBADF, "a stream closed already", fclose(stdin) == 0 && fclose(stdin) == EOF);
}

static int vs(char *s, const char *fmt, ...) { va_list ap; va_start(ap, fmt); int n = vsprintf(s, fmt, ap); va_end(ap); return n; }
static int vsn(char *s, size_t size, const char *fmt, ...) { va_list ap; va_start(ap, fmt); int n = vsnprintf(s, size, fmt, ap); va_end(ap); return n; }
static int vfs(FILE *f, const char *fmt, ...) { va_list ap; va_start(ap, fmt); int n = vfscanf(f, fmt, ap); va_end(ap); return n; }
static int vsc(const char *fmt, ...) { va_list ap; va_start(ap, fmt); int n = vscanf(fmt, ap); va_end(ap); return n; }

/* Text as wide as an int can say, and one more: nothing that long is made.
 * (Not seen through by the compiler, which warns of it.) */
static const char *volatile too_wide = "x%2147483647s";
static const char *volatile past_an_int = "%2147483648s";

static void writing(void)
{
    char buf[40];
    int n;
    FILE *in = fopen(TEXT_FILE, "r");
    E(fwrite, EBADF, "a stream to read", fwrite("x", 1, 1, in) == 0 && ferror(in));
    E(fputc, EBADF, "a stream to read", fputc('x', in) == EOF);
    E(putc, EBADF, "a stream to read", putc('x', in) == EOF);
    E(fputs, EBADF, "a stream to read", fputs("x", in) == EOF);
    E(fprintf, EBADF, "a stream to read", fprintf(in, "x") < 0);
    E(vfprintf, EBADF, "a stream to read", vf(in, "x") < 0);
    fclose(in);
    FILE *out = fopen(NEW_NAME, "w");
    E(vfscanf, EBADF, "a stream to write", vfs(out, "%d", &n) == EOF);
    E(fwrite, EOVERFLOW, "more than memory can hold", fwrite(buf, SIZE_MAX / 2, 3, out) == 0 && ferror(out));
    fclose(out);

    /* A pipe nobody reads, as stdout. */
    HFILE pipe = pipe_without_reader(), one = 1, kept = (HFILE)-1;
    DosDupHandle(1, &kept);
    holds("a pipe as stdout", DosDupHandle(pipe, &one) == NO_ERROR);
    E(fwrite, EPIPE, "nobody reads the pipe", fwrite("x", 1, 1, stdout) == 0);
    E(fputc, EPIPE, "nobody reads the pipe", fputc('x', stdout) == EOF);
    E(putc, EPIPE, "nobody reads the pipe", putc('x', stdout) == EOF);
    E(fputs, EPIPE, "nobody reads the pipe", fputs("x", stdout) == EOF);
    E(putchar, EPIPE, "nobody reads the pipe", putchar('x') == EOF);
    E(puts, EPIPE, "nobody reads the pipe", puts("x") == EOF);
    E(fprintf, EPIPE, "nobody reads the pipe", fprintf(stdout, "x") < 0);
    E(vfprintf, EPIPE, "nobody reads the pipe", vf(stdout, "x") < 0);
    E(printf, EPIPE, "nobody reads the pipe", printf("x") < 0);
    E(vprintf, EPIPE, "nobody reads the pipe", vp("x") < 0);
    DosDupHandle(kept, &one);
    DosClose(kept);
    DosClose(pipe);
    clearerr(stdout);

    E(printf, EOVERFLOW, "a width no int can hold", printf(past_an_int, "") < 0);
    E(vprintf, EOVERFLOW, "a width no int can hold", vp(past_an_int, "") < 0);
    E(fprintf, EOVERFLOW, "a width no int can hold", fprintf(stdout, past_an_int, "") < 0);
    E(vfprintf, EOVERFLOW, "a width no int can hold", vf(stdout, past_an_int, "") < 0);
    E(sprintf, EOVERFLOW, "a width no int can hold", sprintf(buf, past_an_int, "") < 0);
    E(vsprintf, EOVERFLOW, "a width no int can hold", vs(buf, past_an_int, "") < 0);
    E(snprintf, EOVERFLOW, "a character more than an int can count", snprintf(buf, sizeof buf, too_wide, "") < 0);
    E(vsnprintf, EOVERFLOW, "a width no int can hold", vsn(buf, sizeof buf, past_an_int, "") < 0);

    holds("stdin is another file", freopen(NEW_NAME, "w", stdin) == stdin);
    E(vscanf, EBADF, "a stream to write", vsc("%d", &n) == EOF);
    fclose(stdin);
    E(setvbuf, EINVAL, "no such mode", setvbuf(stdout, NULL, 9, 0) != 0);
}

static void positions(void)
{
    FILE *f = fopen(TEXT_FILE, "r+");
    fpos_t at = { -1 };
    E(fseek, EINVAL, "no such whence", fseek(f, 0, 3) == -1);
    E(fseek, EINVAL, "before the file's beginning", fseek(f, -1, SEEK_SET) == -1);
    E(fsetpos, EINVAL, "before the file's beginning", fsetpos(f, &at) != 0);
    fgetc(f);
#if LONG_MAX > 0x7FFFFFFF
    E(fseek, EOVERFLOW, "a position no long can hold", fseek(f, LONG_MIN, SEEK_CUR) == -1);
    E(fseek, EOVERFLOW, "past the largest position", fseek(f, LONG_MAX, SEEK_CUR) == -1);
#else
    /* A file of 3 GB, of which the disk holds nothing. */
    FILE *large = fopen(NEW_NAME, "w+");
    HFILE hf;
    ULONG action;
    DosOpen(NEW_NAME, &hf, &action, 0, 0, OPEN_ACTION_OPEN_IF_EXISTS, OPEN_SHARE_DENYNONE | OPEN_ACCESS_WRITEONLY, NULL);
    holds("a file of 3 GB", DosSetFileSizeL(hf, 3LL << 30) == NO_ERROR);
    DosClose(hf);
    E(fseek, EOVERFLOW, "a position no long can hold", fseek(large, 0, SEEK_END) == -1 && ftell(large) == 0);
    at.offset = 3LL << 30;
    holds("a position past 2 GB by fsetpos", fsetpos(large, &at) == 0);
    E(ftell, EOVERFLOW, "a position no long can hold", ftell(large) == -1);
    at.offset = 0;
    holds("and by fgetpos", fgetpos(large, &at) == 0 && at.offset == 3LL << 30);
    fclose(large);
#endif
    fclose(f);

    /* Numbers. */
    double number = 0;
    f = fopen(TEXT_FILE, "w+");
    fputs("1e400 1e400", f);
    rewind(f);
    E(fscanf, ERANGE, "too large", fscanf(f, "%lf", &number) == 1 && isinf(number));
    E(vfscanf, ERANGE, "too large", vfs(f, "%lf", &number) == 1 && isinf(number));
    fclose(f);
    holds("stdin is that file", freopen(TEXT_FILE, "r", stdin) == stdin);
    E(scanf, ERANGE, "too large", scanf("%lf", &number) == 1 && isinf(number));
    E(vscanf, ERANGE, "too large", vsc("%lf", &number) == 1 && isinf(number));

    /* A pipe, as stdin. */
    HFILE pipe = pipe_to_read(), zero = 0;
    holds("stdin is open again", freopen(TEXT_FILE, "r", stdin) == stdin);
    holds("a pipe as stdin", DosDupHandle(pipe, &zero) == NO_ERROR);
    at.offset = 0;
    E(fseek, ESPIPE, "a pipe", fseek(stdin, 0, SEEK_SET) == -1);
    E(ftell, ESPIPE, "a pipe", ftell(stdin) == -1);
    E(fgetpos, ESPIPE, "a pipe", fgetpos(stdin, &at) != 0);
    E(fsetpos, ESPIPE, "a pipe", fsetpos(stdin, &at) != 0);
    E(rewind, ESPIPE, "a pipe", (rewind(stdin), 1));
}

static void names(void)
{
    E(remove, ENOENT, "a file that is not there", remove(NO_FILE) == -1);
    E(remove, EACCES, "a folder", remove(FOLDER) == -1);
    E(remove, EINVAL, "a sign no name has", remove("C:\\LIBC|ERR") == -1);
    E(remove, ENAMETOOLONG, "a name of 290 bytes", remove(long_name) == -1);
    remove(NEW_NAME);
    E(rename, ENOENT, "a file that is not there", rename(NO_FILE, NEW_NAME) == -1);
    fclose(fopen(NEW_NAME, "w"));
    E(rename, EACCES, "the name of another file", rename(NEW_NAME, TEXT_FILE) == -1);
    E(rename, EINVAL, "a folder into itself", rename(FOLDER, FOLDER "\\IN") == -1);
    E(rename, EINVAL, "a sign no name has", rename(NEW_NAME, "C:\\LIBC|ERR") == -1);
    E(rename, ENAMETOOLONG, "a name of 290 bytes", rename(NEW_NAME, long_name) == -1);
    remove(NEW_NAME);
}

void streams(void)
{
    memset(long_name, 'A', sizeof long_name - 10);
    memcpy(long_name, "C:\\", 3);
    text_file(2048);
    DosCreateDir(FOLDER, NULL);
    opening();
    reading();
    writing();
    positions();
    names();
    DosDeleteDir(FOLDER);
}
