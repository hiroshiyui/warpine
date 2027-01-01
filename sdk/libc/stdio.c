/* SPDX-License-Identifier: GPL-3.0-or-later */
/* stdio.c - Warpine's small C runtime (ADR-0096): streams on OS/2 file
 * handles. Writes go straight to DosWrite (nothing waits in a buffer);
 * reads fill a BUFSIZ read-ahead buffer, which a seek or a write drops.
 * Each stream has a lock, which a function holds from its first look at
 * the stream to its last (C11 7.21.2): a name that begins with `do_`, or
 * that is none of <stdio.h>'s, is called with the lock held. */
#define INCL_DOSFILEMGR
#define INCL_LONGLONG
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
#include <limits.h>
#include <stdint.h>

#include "libc_internal.h"

#define F_READ    0x01
#define F_WRITE   0x02
#define F_APPEND  0x04
#define F_EOF     0x08
#define F_ERR     0x10
#define F_OPEN    0x20
#define F_STATIC  0x40   /* stdin / stdout / stderr */

struct _WARPINE_FILE {
    HFILE  handle;
    int    flags;
    int    unget;         /* a pushed-back byte, or EOF */
    size_t pos, len;      /* the unread part of `buf` */
    unsigned char buf[BUFSIZ];
    char  *tmp_path;      /* tmpfile's file, removed when it closes */
    libc_lock lock;       /* its thread has it `depth` times */
    int    depth;
    int    used;          /* of `open_files`: not free for another */
};

static FILE std_streams[3] = {
    { .handle = HF_STDIN,  .flags = F_OPEN | F_STATIC | F_READ,  .unget = EOF },
    { .handle = HF_STDOUT, .flags = F_OPEN | F_STATIC | F_WRITE, .unget = EOF },
    { .handle = HF_STDERR, .flags = F_OPEN | F_STATIC | F_WRITE, .unget = EOF },
};
FILE *stdin  = &std_streams[0];
FILE *stdout = &std_streams[1];
FILE *stderr = &std_streams[2];

/* The streams fopen gave. One that is closed stays here for the next: its
 * memory is never given back, since exit looks at all of them while other
 * threads run. */
static FILE *open_files[FOPEN_MAX];
static libc_lock files_lock;

/* The stream's lock. A thread may take it again while it has it: fputs
 * from a printf of its own. */
void __libc_lock_stream(FILE *f)
{
    if (__atomic_load_n(&f->lock.owner, __ATOMIC_RELAXED) != __libc_thread_id()) {
        __libc_lock(&f->lock);
        f->depth = 0;    /* not so when its last thread ended with it */
    }
    f->depth++;
}

void __libc_unlock_stream(FILE *f)
{
    if (--f->depth == 0) __libc_unlock(&f->lock);
}

/* `expression`'s value, worked out with the stream's lock held. */
#define WITH_STREAM(f, expression) __extension__ ({ \
    FILE *locked_ = (f); \
    __libc_lock_stream(locked_); \
    __typeof__(expression) value_ = (expression); \
    __libc_unlock_stream(locked_); \
    value_; })

/* The bytes read ahead of what the program has taken. */
static LONGLONG ahead(const FILE *f) { return (LONGLONG)(f->len - f->pos) + (f->unget != EOF ? 1 : 0); }

/* Drop read-ahead: move the file position back to what the caller has
 * consumed. */
static void drop_readahead(FILE *f)
{
    if (ahead(f)) {
        LONGLONG where;
        DosSetFilePtrL(f->handle, -ahead(f), FILE_CURRENT, &where);
    }
    f->pos = f->len = 0;
    f->unget = EOF;
}

/* A mode's access, open action and stream flags; -1 for a mode that is
 * none of r, w, a (with +, b, and C11's x: the file must be a new one). */
static int parse_mode(const char *mode, ULONG *access, ULONG *action_flags, int *flags)
{
    int plus = strchr(mode, '+') != NULL, is_new = strchr(mode, 'x') != NULL;
    *flags = F_OPEN;
    switch (mode[0]) {
    case 'r':
        *access = plus ? OPEN_ACCESS_READWRITE : OPEN_ACCESS_READONLY;
        *action_flags = OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW;
        *flags |= F_READ | (plus ? F_WRITE : 0);
        return 0;
    case 'w':
        *access = plus ? OPEN_ACCESS_READWRITE : OPEN_ACCESS_WRITEONLY;
        *action_flags = (is_new ? OPEN_ACTION_FAIL_IF_EXISTS : OPEN_ACTION_REPLACE_IF_EXISTS) | OPEN_ACTION_CREATE_IF_NEW;
        *flags |= F_WRITE | (plus ? F_READ : 0);
        return 0;
    case 'a':
        *access = plus ? OPEN_ACCESS_READWRITE : OPEN_ACCESS_WRITEONLY;
        *action_flags = (is_new ? OPEN_ACTION_FAIL_IF_EXISTS : OPEN_ACTION_OPEN_IF_EXISTS) | OPEN_ACTION_CREATE_IF_NEW;
        *flags |= F_WRITE | F_APPEND | (plus ? F_READ : 0);
        return 0;
    default:
        return -1;
    }
}

/* Open `path` for a stream; errno set on a failure. */
static APIRET open_path(const char *path, ULONG access, ULONG action_flags, HFILE *handle)
{
    ULONG action;
    APIRET rc = DosOpen(path, handle, &action, 0, FILE_NORMAL, action_flags,
                        access | OPEN_SHARE_DENYNONE | OPEN_FLAGS_NOINHERIT, NULL);
    if (rc != NO_ERROR) errno = __libc_errno_of(rc);
    return rc;
}

/* A stream that is free, or a new one; NULL with errno set. */
static FILE *take_stream(void)
{
    FILE *f = NULL;
    int error = EMFILE;
    __libc_lock(&files_lock);
    for (int i = 0; i < FOPEN_MAX && !f; i++) {
        if (!open_files[i]) {
            FILE *made = calloc(1, sizeof *made);
            if (!made) { error = ENOMEM; break; }
            __atomic_store_n(&open_files[i], made, __ATOMIC_RELEASE);
        }
        if (!open_files[i]->used) { f = open_files[i]; f->used = 1; }
    }
    __libc_unlock(&files_lock);
    if (!f) errno = error;
    return f;
}

/* A closed stream of its own given up. */
static void release(FILE *f) { __atomic_store_n(&f->used, 0, __ATOMIC_RELEASE); }

/* A stream with its file opened; NULL with errno set, and DosOpen's error
 * in *rc_out. */
static FILE *open_stream(const char *path, ULONG access, ULONG action_flags, int flags, APIRET *rc_out)
{
    *rc_out = NO_ERROR;
    FILE *f = take_stream();
    if (!f) return NULL;
    if ((*rc_out = open_path(path, access, action_flags, &f->handle)) != NO_ERROR) { release(f); return NULL; }
    f->unget = EOF;
    f->pos = f->len = 0;
    __atomic_store_n(&f->flags, flags, __ATOMIC_RELEASE);
    return f;
}

FILE *fopen(const char *path, const char *mode)
{
    ULONG access, action_flags;
    int flags;
    APIRET rc;
    if (parse_mode(mode, &access, &action_flags, &flags) != 0) { errno = EINVAL; return NULL; }
    return open_stream(path, access, action_flags, flags, &rc);
}

/* A temporary file's name removed, once its stream no longer needs it. */
static void drop_tmp(FILE *f)
{
    char *path = __atomic_exchange_n(&f->tmp_path, NULL, __ATOMIC_ACQ_REL);
    if (!path) return;
    DosDelete(path);
    free(path);
}

/* The stream closed, if it is open: DosClose's answer. What the program had
 * of it is gone, whatever that is. Of two threads, one of them in exit, only
 * one closes the handle, whose number may be another file's then. */
static APIRET do_close(FILE *f)
{
    APIRET rc = NO_ERROR;
    if (__atomic_fetch_and(&f->flags, ~F_OPEN, __ATOMIC_ACQ_REL) & F_OPEN) rc = DosClose(f->handle);
    drop_tmp(f);
    return rc;
}

/* C99 7.19.5.4: `f` closed and opened again on `path` with `mode`,
 * the same stream; a standard stream keeps its handle number, so that
 * what writes to handle 1 also reaches the new file. A null `path`
 * changes only the mode, within the access the handle has. On a failure
 * the stream is closed and NULL returned. */
static FILE *do_freopen(const char *path, const char *mode, FILE *f)
{
    ULONG access, action_flags;
    int flags;
    if (parse_mode(mode, &access, &action_flags, &flags) != 0) {
        do_close(f);
        errno = EINVAL;
        return NULL;
    }
    if (!path) {
        int want = flags & (F_READ | F_WRITE);
        if (!(f->flags & F_OPEN) || (f->flags & want) != want) {
            do_close(f);
            errno = EBADF;
            return NULL;
        }
        if (f->len || f->unget != EOF) drop_readahead(f);
        f->flags = flags | (f->flags & F_STATIC);
        return f;
    }
    HFILE h;
    int was_open = f->flags & F_OPEN;
    /* A standard stream's handle stays open until DosDupHandle replaces
     * it, so DosOpen cannot hand its number back for the new file. */
    if (!(f->flags & F_STATIC)) do_close(f);
    f->flags &= F_STATIC;
    f->pos = f->len = 0;
    f->unget = EOF;
    if (open_path(path, access, action_flags, &h) != NO_ERROR) {
        int error = errno;
        if ((f->flags & F_STATIC) && was_open) DosClose(f->handle);
        errno = error;
        return NULL;
    }
    if (f->flags & F_STATIC) {
        /* Onto the standard handle (DosDupHandle closes it first). */
        HFILE target = f->handle;
        APIRET rc = DosDupHandle(h, &target);
        DosClose(h);
        if (rc != NO_ERROR) { errno = __libc_errno_of(rc); return NULL; }
    } else {
        f->handle = h;
    }
    f->flags |= flags;
    return f;
}

FILE *freopen(const char *path, const char *mode, FILE *f)
{
    if (!f) { errno = EBADF; return NULL; }
    FILE *again = WITH_STREAM(f, do_freopen(path, mode, f));
    if (!again && !(f->flags & F_STATIC)) release(f);
    return again;
}

/* Temporary names: a counter per process, beside its id. */
static unsigned tmp_counter;

/* C99 7.19.4.4: a name no file has, in the directory TMP (else TEMP)
 * names, or the current one: "T" and four hex digits of the process id,
 * three of a counter, ".TMP" (8.3, as FAT holds). Into `s` (L_tmpnam
 * bytes), or a buffer of the runtime's own; NULL when TMP_MAX names are
 * taken. Warpine's own form (unverified). */
char *tmpnam(char *s)
{
    static char own[L_tmpnam];
    char *out = s ? s : own;
    const char *dir = getenv("TMP");
    if (!dir || !*dir) dir = getenv("TEMP");
    if (!dir) dir = "";
    size_t dlen = strlen(dir);
    /* Room for a separator and the 12-character name. */
    if (dlen + 14 > L_tmpnam) { dir = ""; dlen = 0; }
    const char *sep = dlen && dir[dlen - 1] != '\\' && dir[dlen - 1] != '/' && dir[dlen - 1] != ':' ? "\\" : "";
    PTIB tib;
    PPIB pib;
    DosGetInfoBlocks(&tib, &pib);
    for (int tries = 0; tries < TMP_MAX; tries++) {
        __libc_lock(&files_lock);
        unsigned n = tmp_counter++ % TMP_MAX;
        __libc_unlock(&files_lock);
        snprintf(out, L_tmpnam, "%s%sT%04X%03X.TMP", dir, sep, (unsigned)(pib->pib_ulpid & 0xFFFF), n);
        FILESTATUS3 st;
        if (DosQueryPathInfo(out, FIL_STANDARD, &st, sizeof st) != NO_ERROR) return out;
    }
    errno = EEXIST;
    return NULL;
}

/* C99 7.19.4.3: a new file opened "w+b" under a tmpnam name, made only
 * if no file has the name (so no other process's file is taken), and
 * removed when the stream closes or the program ends. */
FILE *tmpfile(void)
{
    char name[L_tmpnam];
    for (int tries = 0; tries < TMP_MAX; tries++) {
        if (!tmpnam(name)) break;
        APIRET rc;
        FILE *f = open_stream(name, OPEN_ACCESS_READWRITE, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_FAIL_IF_EXISTS,
                              F_OPEN | F_READ | F_WRITE, &rc);
        if (!f) {
            /* Made by another since tmpnam looked: the next name. */
            if (rc == ERROR_OPEN_FAILED || rc == ERROR_FILE_EXISTS) continue;
            return NULL;
        }
        f->tmp_path = strdup(name);
        if (!f->tmp_path) { fclose(f); DosDelete(name); errno = ENOMEM; return NULL; }
        return f;
    }
    errno = EEXIST;
    return NULL;
}

int fclose(FILE *f)
{
    if (!f || !(f->flags & F_OPEN)) { errno = EBADF; return EOF; }
    APIRET rc = WITH_STREAM(f, do_close(f));
    if (!(f->flags & F_STATIC)) release(f);
    if (rc != NO_ERROR) { errno = __libc_errno_of(rc); return EOF; }
    return 0;
}

/* Without the streams' locks: a thread that waits in one (a read from the
 * keyboard) must not keep the program from ending. Nothing waits to be
 * written. */
void __libc_close_streams(void)
{
    for (int i = 0; i < FOPEN_MAX; i++) {
        FILE *f = __atomic_load_n(&open_files[i], __ATOMIC_ACQUIRE);
        if (f) do_close(f);
    }
}

static int out_error(FILE *f, int error)
{
    f->flags |= F_ERR;
    errno = error;
    return EOF;
}

/* The bytes of `count` elements; 0 with the stream's error for more than
 * an object can have. */
static size_t bytes_of(FILE *f, size_t size, size_t count)
{
    size_t total;
    if (!__builtin_mul_overflow(size, count, &total)) return total;
    out_error(f, EOVERFLOW);
    return 0;
}

/* One DosWrite's most: its length is a ULONG at both widths. */
#define WRITE_MAX 0x40000000u

static size_t do_write(const void *buf, size_t total, FILE *f)
{
    if (!(f->flags & F_WRITE)) { out_error(f, EBADF); return 0; }
    if (f->len || f->unget != EOF) drop_readahead(f);
    if (f->flags & F_APPEND) {
        LONGLONG where;
        DosSetFilePtrL(f->handle, 0, FILE_END, &where);
    }
    const unsigned char *p = buf;
    size_t done = 0;
    while (done < total) {
        ULONG wrote = 0;
        size_t left = total - done;
        APIRET rc = DosWrite(f->handle, p + done, left < WRITE_MAX ? (ULONG)left : WRITE_MAX, &wrote);
        if (rc != NO_ERROR || wrote == 0) { out_error(f, rc ? __libc_errno_of(rc) : ENOSPC); break; }
        done += wrote;
    }
    return done;
}

static size_t do_fwrite(const void *buf, size_t size, size_t count, FILE *f)
{
    size_t total = bytes_of(f, size, count);
    return total ? do_write(buf, total, f) / size : 0;
}

size_t fwrite(const void *buf, size_t size, size_t count, FILE *f)
{
    return WITH_STREAM(f, do_fwrite(buf, size, count, f));
}

/* What do_getc gives for an error, apart from the end of the file's EOF. */
#define READ_ERROR (EOF - 1)

/* Refill the read-ahead buffer: 0, or do_getc's EOF or READ_ERROR. The
 * end of a file stays one until the program does something about it (C99
 * 7.19.7.1), also where more could be read: a keyboard, a growing file. */
static int fill(FILE *f)
{
    if (f->flags & F_EOF) return EOF;
    ULONG got = 0;
    APIRET rc = DosRead(f->handle, f->buf, sizeof f->buf, &got);
    f->pos = 0;
    f->len = got;
    if (rc != NO_ERROR) { f->len = 0; out_error(f, __libc_errno_of(rc)); return READ_ERROR; }
    if (got == 0) { f->flags |= F_EOF; return EOF; }
    return 0;
}

static int do_getc(FILE *f)
{
    if (!(f->flags & F_READ)) { out_error(f, EBADF); return READ_ERROR; }
    if (f->unget != EOF) {
        int c = f->unget;
        f->unget = EOF;
        return c;
    }
    if (f->pos == f->len) {
        int failed = fill(f);
        if (failed) return failed;
    }
    return f->buf[f->pos++];
}

int fgetc(FILE *f)
{
    int c = WITH_STREAM(f, do_getc(f));
    return c < 0 ? EOF : c;
}

int getc(FILE *f)    { return fgetc(f); }
int getchar(void)    { return fgetc(stdin); }

static int do_ungetc(int c, FILE *f)
{
    if (c == EOF || f->unget != EOF || !(f->flags & F_READ)) return EOF;
    f->unget = (unsigned char)c;
    f->flags &= ~F_EOF;
    return (unsigned char)c;
}

int ungetc(int c, FILE *f) { return WITH_STREAM(f, do_ungetc(c, f)); }

static size_t do_fread(void *buf, size_t size, size_t count, FILE *f)
{
    size_t total = bytes_of(f, size, count), done = 0;
    unsigned char *p = buf;
    while (done < total) {
        int c = do_getc(f);
        if (c < 0) break;
        p[done++] = (unsigned char)c;
        size_t avail = f->len - f->pos;
        if (avail > total - done) avail = total - done;
        memcpy(p + done, f->buf + f->pos, avail);
        f->pos += avail;
        done += avail;
    }
    return size ? done / size : 0;
}

size_t fread(void *buf, size_t size, size_t count, FILE *f)
{
    return WITH_STREAM(f, do_fread(buf, size, count, f));
}

static char *do_fgets(char *buf, int size, FILE *f)
{
    int n = 0;
    while (n < size - 1) {
        int c = do_getc(f);
        /* (C99 7.19.7.2: nothing read before the end, or an error.) */
        if (c == READ_ERROR || (c == EOF && n == 0)) return NULL;
        if (c == EOF) break;
        buf[n++] = (char)c;
        if (c == '\n') break;
    }
    buf[n] = '\0';
    return buf;
}

char *fgets(char *buf, int size, FILE *f)
{
    if (size <= 0) { errno = EINVAL; return NULL; }
    return WITH_STREAM(f, do_fgets(buf, size, f));
}

int fputc(int c, FILE *f)
{
    unsigned char ch = (unsigned char)c;
    return WITH_STREAM(f, do_write(&ch, 1, f)) == 1 ? ch : EOF;
}

int putc(int c, FILE *f) { return fputc(c, f); }
int putchar(int c)       { return fputc(c, stdout); }

static int do_puts(const char *s, FILE *f)
{
    size_t n = strlen(s);
    return n == 0 || do_write(s, n, f) == n ? 0 : EOF;
}

int fputs(const char *s, FILE *f) { return WITH_STREAM(f, do_puts(s, f)); }

int puts(const char *s)
{
    return WITH_STREAM(stdout, do_puts(s, stdout) == EOF || do_puts("\n", stdout) == EOF) ? EOF : 0;
}

/* Nothing is ever buffered for output, so every mode is accepted and
 * changes nothing. */
int setvbuf(FILE *f, char *buf, int mode, size_t size)
{
    (void)f; (void)buf; (void)size;
    if (mode == _IOFBF || mode == _IOLBF || mode == _IONBF) return 0;
    errno = EINVAL;
    return -1;
}

/* setvbuf with a buffer of BUFSIZ bytes, or none (C99 7.19.5.5). */
void setbuf(FILE *f, char *buf)
{
    setvbuf(f, buf, buf ? _IOFBF : _IONBF, BUFSIZ);
}

int fflush(FILE *f)
{
    (void)f;   /* nothing is ever buffered for output */
    return 0;
}

/* DosSetFilePtrL, its answer as errno's. */
static int move_to(FILE *f, LONGLONG offset, ULONG method, LONGLONG *where)
{
    APIRET rc = DosSetFilePtrL(f->handle, offset, method, where);
    if (rc == NO_ERROR) return 0;
    errno = __libc_errno_of(rc);
    return -1;
}

/* The position moved, which may be no more than `most` then. A call that
 * fails leaves it where it was. */
static int do_seek(FILE *f, LONGLONG offset, int whence, LONGLONG most)
{
    static const ULONG methods[] = { [SEEK_SET] = FILE_BEGIN, [SEEK_CUR] = FILE_CURRENT, [SEEK_END] = FILE_END };
    LONGLONG before, where;
    if (whence != SEEK_SET && whence != SEEK_CUR && whence != SEEK_END) { errno = EINVAL; return -1; }
    if (whence == SEEK_CUR && __builtin_sub_overflow(offset, ahead(f), &offset)) { errno = EOVERFLOW; return -1; }
    if (move_to(f, 0, FILE_CURRENT, &before) != 0) return -1;
    if (move_to(f, offset, methods[whence], &where) != 0) {
        /* OS/2 has one error for both ends. */
        if (errno == EINVAL && offset > 0) errno = EOVERFLOW;
        return -1;
    }
    if (where > most) {
        move_to(f, before, FILE_BEGIN, &where);
        errno = EOVERFLOW;
        return -1;
    }
    f->pos = f->len = 0;
    f->unget = EOF;
    f->flags &= ~F_EOF;
    return 0;
}

int fseek(FILE *f, long offset, int whence) { return WITH_STREAM(f, do_seek(f, offset, whence, LONG_MAX)); }

/* Where the program is in the file, or -1. (A byte pushed back at the
 * file's beginning has no place: C99 7.19.7.11 leaves it open.) */
static LONGLONG do_tell(FILE *f)
{
    LONGLONG where;
    if (move_to(f, 0, FILE_CURRENT, &where) != 0) return -1;
    return where > ahead(f) ? where - ahead(f) : 0;
}

long ftell(FILE *f)
{
    LONGLONG at = WITH_STREAM(f, do_tell(f));
    if (at > LONG_MAX) { errno = EOVERFLOW; return -1; }
    return (long)at;
}

void rewind(FILE *f)
{
    __libc_lock_stream(f);
    do_seek(f, 0, SEEK_SET, LLONG_MAX);
    f->flags &= ~F_ERR;
    __libc_unlock_stream(f);
}

/* The position, past what a long can say too, and back (C99 7.19.9.1,
 * 7.19.9.3). */
int fgetpos(FILE *f, fpos_t *pos)
{
    LONGLONG at = WITH_STREAM(f, do_tell(f));
    if (at < 0) return -1;
    pos->offset = at;
    return 0;
}

int fsetpos(FILE *f, const fpos_t *pos)
{
    return WITH_STREAM(f, do_seek(f, pos->offset, SEEK_SET, LLONG_MAX));
}

/* "s: " (when s is neither NULL nor empty), errno's message and a new
 * line, on stderr (C99 7.19.10.4). */
void perror(const char *s)
{
    const char *msg = strerror(errno);
    __libc_lock_stream(stderr);
    if (s && *s) { do_puts(s, stderr); do_puts(": ", stderr); }
    do_puts(msg, stderr);
    do_puts("\n", stderr);
    __libc_unlock_stream(stderr);
}

static int do_clear(FILE *f) { return f->flags &= ~(F_EOF | F_ERR); }

int feof(FILE *f)        { return WITH_STREAM(f, (f->flags & F_EOF) != 0); }
int ferror(FILE *f)      { return WITH_STREAM(f, (f->flags & F_ERR) != 0); }
void clearerr(FILE *f)   { (void)WITH_STREAM(f, do_clear(f)); }

int remove(const char *path)
{
    APIRET rc = DosDelete(path);
    if (rc != NO_ERROR) { errno = __libc_errno_of(rc); return -1; }
    return 0;
}

int rename(const char *from, const char *to)
{
    APIRET rc = DosMove(from, to);
    if (rc != NO_ERROR) { errno = __libc_errno_of(rc); return -1; }
    return 0;
}

/* ── printf to streams ──────────────────────────────────────────────── */

/* Formatted text gathers here and goes out in one write per call. */
typedef struct {
    FILE  *f;
    size_t len;
    int    failed;   /* not all could be written */
    char   buf[256];
} stream_sink;

static void stream_flush(stream_sink *k)
{
    if (k->len && !k->failed && do_write(k->buf, k->len, k->f) != k->len) k->failed = 1;
    k->len = 0;
}

static void stream_put(void *ctx, const char *s, size_t n)
{
    stream_sink *k = ctx;
    while (n) {
        if (k->len == sizeof k->buf) stream_flush(k);
        size_t room = sizeof k->buf - k->len;
        size_t take = n < room ? n : room;
        memcpy(k->buf + k->len, s, take);
        k->len += take;
        s += take;
        n -= take;
    }
}

/* C99 7.19.6.1: negative when this call could not write, whatever became
 * of those before it. */
int vfprintf(FILE *f, const char *fmt, va_list ap)
{
    stream_sink k;
    k.f = f;
    k.len = 0;
    k.failed = 0;
    __libc_lock_stream(f);
    int n = __libc_format(stream_put, &k, fmt, ap);
    stream_flush(&k);
    __libc_unlock_stream(f);
    return k.failed ? -1 : n;
}

int vprintf(const char *fmt, va_list ap) { return vfprintf(stdout, fmt, ap); }

int fprintf(FILE *f, const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int n = vfprintf(f, fmt, ap);
    va_end(ap);
    return n;
}

int printf(const char *fmt, ...)
{
    va_list ap;
    va_start(ap, fmt);
    int n = vfprintf(stdout, fmt, ap);
    va_end(ap);
    return n;
}
