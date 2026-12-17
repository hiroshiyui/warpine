/* SPDX-License-Identifier: GPL-3.0-or-later */
/* stdio.c - Warpine's small C runtime (ADR-0096): streams on OS/2 file
 * handles. Writes go straight to DosWrite (nothing waits in a buffer);
 * reads fill a BUFSIZ read-ahead buffer, which a seek or a write drops.
 * freopen, tmpfile and tmpnam since round nine T3. */
#define INCL_DOSFILEMGR
#define INCL_DOSERRORS
#include <os2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>

#include "libc_internal.h"

#define F_READ    0x01
#define F_WRITE   0x02
#define F_APPEND  0x04
#define F_EOF     0x08
#define F_ERR     0x10
#define F_OPEN    0x20
#define F_STATIC  0x40   /* stdin / stdout / stderr: never freed */

struct _WARPINE_FILE {
    HFILE  handle;
    int    flags;
    int    unget;         /* a pushed-back byte, or EOF */
    size_t pos, len;      /* the unread part of `buf` */
    unsigned char buf[BUFSIZ];
    char  *tmp_path;      /* tmpfile's file, removed when it closes */
};

static FILE std_streams[3] = {
    { HF_STDIN,  F_OPEN | F_STATIC | F_READ,  EOF, 0, 0, {0}, NULL },
    { HF_STDOUT, F_OPEN | F_STATIC | F_WRITE, EOF, 0, 0, {0}, NULL },
    { HF_STDERR, F_OPEN | F_STATIC | F_WRITE, EOF, 0, 0, {0}, NULL },
};
FILE *stdin  = &std_streams[0];
FILE *stdout = &std_streams[1];
FILE *stderr = &std_streams[2];

static FILE *open_files[FOPEN_MAX];
static libc_lock files_lock;

/* Drop read-ahead: move the file position back to what the caller has
 * consumed. */
static void drop_readahead(FILE *f)
{
    long back = (long)(f->len - f->pos) + (f->unget != EOF ? 1 : 0);
    if (back) {
        ULONG where;
        DosSetFilePtr(f->handle, -back, FILE_CURRENT, &where);
    }
    f->pos = f->len = 0;
    f->unget = EOF;
}

/* A mode's access, open action and stream flags; -1 for a mode that is
 * none of r, w, a (with + and b). */
static int parse_mode(const char *mode, ULONG *access, ULONG *action_flags, int *flags)
{
    int plus = strchr(mode, '+') != NULL;
    *flags = F_OPEN;
    switch (mode[0]) {
    case 'r':
        *access = plus ? OPEN_ACCESS_READWRITE : OPEN_ACCESS_READONLY;
        *action_flags = OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_FAIL_IF_NEW;
        *flags |= F_READ | (plus ? F_WRITE : 0);
        return 0;
    case 'w':
        *access = plus ? OPEN_ACCESS_READWRITE : OPEN_ACCESS_WRITEONLY;
        *action_flags = OPEN_ACTION_REPLACE_IF_EXISTS | OPEN_ACTION_CREATE_IF_NEW;
        *flags |= F_WRITE | (plus ? F_READ : 0);
        return 0;
    case 'a':
        *access = plus ? OPEN_ACCESS_READWRITE : OPEN_ACCESS_WRITEONLY;
        *action_flags = OPEN_ACTION_OPEN_IF_EXISTS | OPEN_ACTION_CREATE_IF_NEW;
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

/* A new stream in a free slot, its file opened; NULL with errno set,
 * and DosOpen's error in *rc_out. */
static FILE *open_stream(const char *path, ULONG access, ULONG action_flags, int flags, APIRET *rc_out)
{
    *rc_out = NO_ERROR;
    FILE *f = malloc(sizeof *f);
    if (!f) return NULL;
    f->flags = 0;
    f->tmp_path = NULL;
    /* A slot first: a stream past FOPEN_MAX would be one nothing tracks,
     * left unflushed at exit (code review 2026-12-03). */
    int slot = -1;
    __libc_lock(&files_lock);
    for (int i = 0; i < FOPEN_MAX; i++)
        if (!open_files[i]) { open_files[i] = f; slot = i; break; }
    __libc_unlock(&files_lock);
    if (slot < 0) {
        free(f);
        errno = EMFILE;
        return NULL;
    }
    if ((*rc_out = open_path(path, access, action_flags, &f->handle)) != NO_ERROR) {
        __libc_lock(&files_lock);
        open_files[slot] = NULL;
        __libc_unlock(&files_lock);
        free(f);
        return NULL;
    }
    f->unget = EOF;
    f->pos = f->len = 0;
    f->flags = flags;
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

/* A closed stream of its own given up: its slot and its memory. */
static void release(FILE *f)
{
    __libc_lock(&files_lock);
    for (int i = 0; i < FOPEN_MAX; i++)
        if (open_files[i] == f) open_files[i] = NULL;
    __libc_unlock(&files_lock);
    free(f);
}

/* A temporary file's name removed, once its stream no longer needs it. */
static void drop_tmp(FILE *f)
{
    if (!f->tmp_path) return;
    DosDelete(f->tmp_path);
    free(f->tmp_path);
    f->tmp_path = NULL;
}

/* C99 7.19.5.4: `f` closed and opened again on `path` with `mode`,
 * the same stream; a standard stream keeps its handle number, so that
 * what writes to handle 1 also reaches the new file. A null `path`
 * changes only the mode, within the access the handle has. On a failure
 * the stream is closed and NULL returned. */
FILE *freopen(const char *path, const char *mode, FILE *f)
{
    ULONG access, action_flags;
    int flags;
    if (!f) { errno = EBADF; return NULL; }
    if (parse_mode(mode, &access, &action_flags, &flags) != 0) {
        fclose(f);
        errno = EINVAL;
        return NULL;
    }
    if (!path) {
        int want = flags & (F_READ | F_WRITE);
        if (!(f->flags & F_OPEN) || (f->flags & want) != want) {
            fclose(f);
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
    if (was_open && !(f->flags & F_STATIC)) DosClose(f->handle);
    f->flags &= F_STATIC;
    drop_tmp(f);
    f->pos = f->len = 0;
    f->unget = EOF;
    if (open_path(path, access, action_flags, &h) != NO_ERROR) {
        if (f->flags & F_STATIC) {
            if (was_open) DosClose(f->handle);
        } else {
            release(f);
        }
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
    APIRET rc = DosClose(f->handle);
    f->flags &= ~F_OPEN;
    drop_tmp(f);
    if (!(f->flags & F_STATIC)) release(f);
    if (rc != NO_ERROR) { errno = __libc_errno_of(rc); return EOF; }
    return 0;
}

void __libc_close_streams(void)
{
    for (int i = 0; i < FOPEN_MAX; i++)
        if (open_files[i]) fclose(open_files[i]);
}

size_t fwrite(const void *buf, size_t size, size_t count, FILE *f)
{
    size_t total = size * count;
    if (!total) return 0;
    if (!(f->flags & F_WRITE)) { f->flags |= F_ERR; errno = EBADF; return 0; }
    if (f->len || f->unget != EOF) drop_readahead(f);
    if (f->flags & F_APPEND) {
        ULONG where;
        DosSetFilePtr(f->handle, 0, FILE_END, &where);
    }
    const unsigned char *p = buf;
    size_t done = 0;
    while (done < total) {
        ULONG wrote = 0;
        APIRET rc = DosWrite(f->handle, p + done, total - done, &wrote);
        if (rc != NO_ERROR || wrote == 0) {
            f->flags |= F_ERR;
            errno = rc ? __libc_errno_of(rc) : ENOSPC;
            break;
        }
        done += wrote;
    }
    return done / size;
}

/* Refill the read-ahead buffer; 0 at the end of the file or on an error. */
static int fill(FILE *f)
{
    ULONG got = 0;
    APIRET rc = DosRead(f->handle, f->buf, sizeof f->buf, &got);
    f->pos = 0;
    f->len = got;
    if (rc != NO_ERROR) { f->flags |= F_ERR; errno = __libc_errno_of(rc); return 0; }
    if (got == 0) { f->flags |= F_EOF; return 0; }
    return 1;
}

int fgetc(FILE *f)
{
    if (!(f->flags & F_READ)) { f->flags |= F_ERR; errno = EBADF; return EOF; }
    if (f->unget != EOF) {
        int c = f->unget;
        f->unget = EOF;
        return c;
    }
    if (f->pos == f->len && !fill(f)) return EOF;
    return f->buf[f->pos++];
}

int getc(FILE *f)    { return fgetc(f); }
int getchar(void)    { return fgetc(stdin); }

int ungetc(int c, FILE *f)
{
    if (c == EOF || f->unget != EOF) return EOF;
    f->unget = (unsigned char)c;
    f->flags &= ~F_EOF;
    return (unsigned char)c;
}

size_t fread(void *buf, size_t size, size_t count, FILE *f)
{
    size_t total = size * count, done = 0;
    unsigned char *p = buf;
    while (done < total) {
        int c = fgetc(f);
        if (c == EOF) break;
        p[done++] = (unsigned char)c;
        size_t avail = f->len - f->pos;
        if (avail > total - done) avail = total - done;
        memcpy(p + done, f->buf + f->pos, avail);
        f->pos += avail;
        done += avail;
    }
    return size ? done / size : 0;
}

char *fgets(char *buf, int size, FILE *f)
{
    int n = 0;
    while (n < size - 1) {
        int c = fgetc(f);
        if (c == EOF) break;
        buf[n++] = (char)c;
        if (c == '\n') break;
    }
    if (n == 0 || size <= 0) return NULL;
    buf[n] = '\0';
    return buf;
}

int fputc(int c, FILE *f)
{
    unsigned char ch = (unsigned char)c;
    return fwrite(&ch, 1, 1, f) == 1 ? ch : EOF;
}

int putc(int c, FILE *f) { return fputc(c, f); }
int putchar(int c)       { return fputc(c, stdout); }

int fputs(const char *s, FILE *f)
{
    size_t n = strlen(s);
    return fwrite(s, 1, n, f) == n ? 0 : EOF;
}

int puts(const char *s)
{
    return (fputs(s, stdout) == EOF || fputc('\n', stdout) == EOF) ? EOF : 0;
}

/* Nothing is ever buffered for output, so every mode is accepted and
 * changes nothing. */
int setvbuf(FILE *f, char *buf, int mode, size_t size)
{
    (void)f; (void)buf; (void)size;
    return (mode == _IOFBF || mode == _IOLBF || mode == _IONBF) ? 0 : -1;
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

int fseek(FILE *f, long offset, int whence)
{
    if (whence == SEEK_CUR) offset -= (long)(f->len - f->pos) + (f->unget != EOF ? 1 : 0);
    f->pos = f->len = 0;
    f->unget = EOF;
    ULONG where;
    ULONG method = whence == SEEK_SET ? FILE_BEGIN : whence == SEEK_CUR ? FILE_CURRENT : FILE_END;
    APIRET rc = DosSetFilePtr(f->handle, offset, method, &where);
    if (rc != NO_ERROR) { errno = __libc_errno_of(rc); return -1; }
    f->flags &= ~F_EOF;
    return 0;
}

long ftell(FILE *f)
{
    ULONG where;
    APIRET rc = DosSetFilePtr(f->handle, 0, FILE_CURRENT, &where);
    if (rc != NO_ERROR) { errno = __libc_errno_of(rc); return -1; }
    return (long)where - (long)(f->len - f->pos) - (f->unget != EOF ? 1 : 0);
}

void rewind(FILE *f)     { fseek(f, 0, SEEK_SET); f->flags &= ~F_ERR; }

/* The position as ftell gives it, and back (C99 7.19.9.1, 7.19.9.3). */
int fgetpos(FILE *f, fpos_t *pos)
{
    long at = ftell(f);
    if (at < 0) return -1;
    pos->offset = at;
    return 0;
}

int fsetpos(FILE *f, const fpos_t *pos)
{
    return fseek(f, pos->offset, SEEK_SET);
}

/* "s: " (when s is neither NULL nor empty), errno's message and a new
 * line, on stderr (C99 7.19.10.4). */
void perror(const char *s)
{
    const char *msg = strerror(errno);
    if (s && *s) { fputs(s, stderr); fputs(": ", stderr); }
    fputs(msg, stderr);
    fputc('\n', stderr);
}
int feof(FILE *f)        { return (f->flags & F_EOF) != 0; }
int ferror(FILE *f)      { return (f->flags & F_ERR) != 0; }
void clearerr(FILE *f)   { f->flags &= ~(F_EOF | F_ERR); }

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
    char   buf[256];
} stream_sink;

static void stream_put(void *ctx, const char *s, size_t n)
{
    stream_sink *k = ctx;
    while (n) {
        if (k->len == sizeof k->buf) {
            fwrite(k->buf, 1, k->len, k->f);
            k->len = 0;
        }
        size_t room = sizeof k->buf - k->len;
        size_t take = n < room ? n : room;
        memcpy(k->buf + k->len, s, take);
        k->len += take;
        s += take;
        n -= take;
    }
}

int vfprintf(FILE *f, const char *fmt, va_list ap)
{
    stream_sink k;
    k.f = f;
    k.len = 0;
    int n = __libc_format(stream_put, &k, fmt, ap);
    if (k.len) fwrite(k.buf, 1, k.len, f);
    return ferror(f) ? -1 : n;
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
