/* SPDX-License-Identifier: GPL-3.0-or-later */
/* string.c - Warpine's small C runtime (ADR-0096). The compilers also call
 * memcpy, memmove, memset and memcmp on their own, so these must not be
 * turned back into calls to themselves (-ffreestanding implies
 * -fno-builtin, and the loops below are plain). */
#include <string.h>
#include <stdlib.h>
#include <ctype.h>
#include <errno.h>
#include "libc_internal.h"

void *memcpy(void *dst, const void *src, size_t n)
{
    unsigned char *d = dst;
    const unsigned char *s = src;
    while (n--) *d++ = *s++;
    return dst;
}

void *memmove(void *dst, const void *src, size_t n)
{
    unsigned char *d = dst;
    const unsigned char *s = src;
    if (d < s) {
        while (n--) *d++ = *s++;
    } else if (d > s) {
        d += n; s += n;
        while (n--) *--d = *--s;
    }
    return dst;
}

void *memset(void *dst, int c, size_t n)
{
    unsigned char *d = dst;
    while (n--) *d++ = (unsigned char)c;
    return dst;
}

int memcmp(const void *a, const void *b, size_t n)
{
    const unsigned char *x = a, *y = b;
    for (; n; n--, x++, y++)
        if (*x != *y) return *x - *y;
    return 0;
}

void *memchr(const void *s, int c, size_t n)
{
    const unsigned char *p = s;
    for (; n; n--, p++)
        if (*p == (unsigned char)c) return (void *)p;
    return NULL;
}

size_t strlen(const char *s)
{
    const char *p = s;
    while (*p) p++;
    return (size_t)(p - s);
}

size_t strnlen(const char *s, size_t max)
{
    size_t n = 0;
    while (n < max && s[n]) n++;
    return n;
}

char *strcpy(char *dst, const char *src)
{
    char *d = dst;
    while ((*d++ = *src++)) { }
    return dst;
}

char *strncpy(char *dst, const char *src, size_t n)
{
    size_t i = 0;
    for (; i < n && src[i]; i++) dst[i] = src[i];
    for (; i < n; i++) dst[i] = '\0';
    return dst;
}

char *strcat(char *dst, const char *src)
{
    strcpy(dst + strlen(dst), src);
    return dst;
}

char *strncat(char *dst, const char *src, size_t n)
{
    char *d = dst + strlen(dst);
    while (n-- && *src) *d++ = *src++;
    *d = '\0';
    return dst;
}

int strcmp(const char *a, const char *b)
{
    while (*a && *a == *b) { a++; b++; }
    return (unsigned char)*a - (unsigned char)*b;
}

int strncmp(const char *a, const char *b, size_t n)
{
    for (; n; n--, a++, b++) {
        if (*a != *b) return (unsigned char)*a - (unsigned char)*b;
        if (!*a) break;
    }
    return 0;
}

int stricmp(const char *a, const char *b)
{
    int x, y;
    do {
        x = tolower((unsigned char)*a++);
        y = tolower((unsigned char)*b++);
    } while (x && x == y);
    return x - y;
}

int strnicmp(const char *a, const char *b, size_t n)
{
    for (; n; n--) {
        int x = tolower((unsigned char)*a++), y = tolower((unsigned char)*b++);
        if (x != y) return x - y;
        if (!x) break;
    }
    return 0;
}

char *strchr(const char *s, int c)
{
    for (;; s++) {
        if (*s == (char)c) return (char *)s;
        if (!*s) return NULL;
    }
}

char *strrchr(const char *s, int c)
{
    const char *last = NULL;
    for (;; s++) {
        if (*s == (char)c) last = s;
        if (!*s) return (char *)last;
    }
}

char *strstr(const char *haystack, const char *needle)
{
    size_t n = strlen(needle);
    if (!n) return (char *)haystack;
    for (; *haystack; haystack++)
        if (*haystack == *needle && !strncmp(haystack, needle, n)) return (char *)haystack;
    return NULL;
}

size_t strspn(const char *s, const char *accept)
{
    size_t n = 0;
    while (s[n] && strchr(accept, s[n])) n++;
    return n;
}

size_t strcspn(const char *s, const char *reject)
{
    size_t n = 0;
    while (s[n] && !strchr(reject, s[n])) n++;
    return n;
}

char *strpbrk(const char *s, const char *accept)
{
    s += strcspn(s, accept);
    return *s ? (char *)s : NULL;
}

char *strtok_r(char *s, const char *delim, char **save)
{
    if (!s) s = *save;
    s += strspn(s, delim);
    if (!*s) { *save = s; return NULL; }
    char *end = s + strcspn(s, delim);
    if (*end) *end++ = '\0';
    *save = end;
    return s;
}

char *strtok(char *s, const char *delim)
{
    static char *save;
    return strtok_r(s, delim, &save);
}

char *strdup(const char *s)
{
    size_t n = strlen(s) + 1;
    char *d = malloc(n);
    return d ? memcpy(d, s, n) : NULL;
}

char *strerror(int errnum)
{
    switch (errnum) {
    case 0:       return "No error";
    case EPERM:   return "Operation not permitted";
    case ENOENT:  return "No such file or directory";
    case EINTR:   return "Interrupted";
    case EIO:     return "Input/output error";
    case ENOEXEC: return "Not a program that can be run";
    case EBADF:   return "Bad file handle";
    case EAGAIN:  return "Resource temporarily unavailable";
    case ENOMEM:  return "Not enough memory";
    case EACCES:  return "Access denied";
    case EBUSY:   return "In use";
    case EEXIST:  return "File exists";
    case EXDEV:   return "Not on the same drive";
    case ENOTDIR: return "Not a directory";
    case EISDIR:  return "Is a directory";
    case EINVAL:  return "Invalid argument";
    case EMFILE:  return "Too many open files";
    case ENOSPC:  return "No space left on device";
    case ESPIPE:  return "Invalid seek";
    case EROFS:   return "Read-only drive";
    case EPIPE:   return "Broken pipe";
    case EDOM:    return "Argument out of domain";
    case ERANGE:  return "Result out of range";
    case ENAMETOOLONG: return "File name too long";
    case EOVERFLOW:    return "Value too large";
    default:      return "Unknown error";
    }
}

const struct libc_locale *__libc_locale;

/* The C locale collates by byte value (C99 7.21.4.3, 7.21.4.5): strxfrm's
 * form is the string itself. */
int strcoll(const char *a, const char *b)
{
    int order;
    if (__libc_locale && __libc_locale->strcoll && __libc_locale->strcoll(a, b, &order)) return order;
    return strcmp(a, b);
}

size_t strxfrm(char *dst, const char *src, size_t n)
{
    size_t len;
    if (__libc_locale && __libc_locale->strxfrm && __libc_locale->strxfrm(dst, src, n, &len)) return len;
    len = strlen(src);
    if (n) {
        size_t k = len < n ? len + 1 : n;
        memcpy(dst, src, k);
        if (len >= n) dst[n - 1] = '\0';
    }
    return len;
}
