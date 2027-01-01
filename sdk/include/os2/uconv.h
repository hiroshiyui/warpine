/* SPDX-License-Identifier: GPL-3.0-or-later */
/* os2/uconv.h - the Unicode conversion calls of UCONV.DLL (ULS).
 *
 * Written from IBM's public Unicode Functions reference (the ULS
 * conversion calls): a conversion object names a codepage ("IBM-850",
 * "UTF-8"); UniUconvToUcs converts its bytes to UCS-2 and UniUconvFromUcs
 * back, each moving its buffer pointers and counts past what it
 * converted. Warpine's UCONV (src/loader/uconv.rs) converts the
 * codepages its codepage tables know. */
#ifndef WARPINE_OS2_UCONV_H
#define WARPINE_OS2_UCONV_H

#include <os2/ulserrno.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Resource scripts (os2rc defines RC_INVOKED) see the constants only. */
#ifndef RC_INVOKED
#include <stddef.h>

typedef unsigned short UniChar;
typedef void          *UconvObject;

/* The byte order of UniChars, by what a byte order mark looks like. */
typedef struct _conv_endian_rec {
    USHORT source;
    USHORT target;
} conv_endian_t;

/* A conversion object's attributes, the same 60 bytes in every program.
 * UniSetUconvObject takes options, state, endian, displaymask, converttype
 * and the substitution characters; the others say what the codepage is. */
typedef struct _uconv_attribute_t {
    ULONG         version;       /* 0 */
    char          mb_min_len;
    char          mb_max_len;
    char          usc_min_len;
    char          usc_max_len;
    USHORT        esid;
    char          options;       /* UCONV_OPTION_* */
    char          state;
    conv_endian_t endian;        /* ENDIAN_* */
    ULONG         displaymask;   /* DSPMASK_* */
    ULONG         converttype;   /* CVTTYPE_* */
    USHORT        subchar_len;
    USHORT        subuni_len;
    char          subchar[16];
    UniChar       subuni[8];
} uconv_attribute_t;

/* A range of user-defined characters. */
typedef struct {
    USHORT first;
    USHORT last;
} udcrange_t;
#endif /* RC_INVOKED */

#define UCONV_OPTION_SUBSTITUTE_FROM_UNICODE 1
#define UCONV_OPTION_SUBSTITUTE_TO_UNICODE   2
#define UCONV_OPTION_SUBSTITUTE_BOTH         3

#define ENDIAN_SYSTEM 0x0000
#define ENDIAN_BIG    0xfeff
#define ENDIAN_LITTLE 0xfffe

#define CVTTYPE_CTRL7F 1
#define CVTTYPE_CDRA   2
#define CVTTYPE_PATH   4

#define DSPMASK_DATA    0xffffffff
#define DSPMASK_DISPLAY 0x00000000
#define DSPMASK_TAB     0x00000200
#define DSPMASK_LF      0x00000400
#define DSPMASK_CR      0x00002000
#define DSPMASK_CRLF    0x00002400

#ifndef RC_INVOKED
int APIENTRY UniCreateUconvObject(UniChar *code_set, UconvObject *uobj);
int APIENTRY UniFreeUconvObject(UconvObject uobj);
int APIENTRY UniUconvToUcs(UconvObject uobj, void **inbuf, size_t *inbytesleft,
                           UniChar **ucsbuf, size_t *UniCharsleft, size_t *nonidentical);
int APIENTRY UniUconvFromUcs(UconvObject uobj, UniChar **ucsbuf, size_t *UniCharsleft,
                             void **outbuf, size_t *outbytesleft, size_t *nonidentical);
/* "IBM-850" for 850: the name UniCreateUconvObject takes. */
int APIENTRY UniMapCpToUcsCp(ULONG code_page, UniChar *code_set, size_t n);
/* What is NULL is not filled. first and other: for each byte, the length of
 * the character it begins (0: none), and whether it can follow. */
int APIENTRY UniQueryUconvObject(UconvObject uobj, uconv_attribute_t *attr, size_t size,
                                 char first[256], char other[256], udcrange_t udcrange[32]);
int APIENTRY UniSetUconvObject(UconvObject uobj, uconv_attribute_t *attr);
/* NUL-terminated strings; size is the room in str's bytes, in ucs's UniChars. */
int APIENTRY UniStrFromUcs(UconvObject uobj, char *str, UniChar *ucs, int size);
int APIENTRY UniStrToUcs(UconvObject uobj, UniChar *ucs, char *str, int size);
#endif /* RC_INVOKED */

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_OS2_UCONV_H */
