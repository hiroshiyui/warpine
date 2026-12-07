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

#ifdef __cplusplus
extern "C" {
#endif

/* Resource scripts (os2rc defines RC_INVOKED) see the constants only. */
#ifndef RC_INVOKED
#include <stddef.h>

typedef unsigned short UniChar;
typedef void          *UconvObject;
#endif /* RC_INVOKED */

/* Return codes (ULS_API_ERROR_BASE 0x20400 plus an index). */
#define ULS_SUCCESS          0
#define ULS_ILLEGALSEQUENCE  0x20402
#define ULS_INVALID          0x2040E
#define ULS_NOMEMORY         0x2040D
#define ULS_BADOBJECT        0x2040F
#define ULS_BUFFERFULL       0x20412

#ifndef RC_INVOKED
int APIENTRY UniCreateUconvObject(UniChar *code_set, UconvObject *uobj);
int APIENTRY UniFreeUconvObject(UconvObject uobj);
int APIENTRY UniUconvToUcs(UconvObject uobj, void **inbuf, size_t *inbytesleft,
                           UniChar **ucsbuf, size_t *UniCharsleft, size_t *nonidentical);
int APIENTRY UniUconvFromUcs(UconvObject uobj, UniChar **ucsbuf, size_t *UniCharsleft,
                             void **outbuf, size_t *outbytesleft, size_t *nonidentical);
#endif /* RC_INVOKED */

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_OS2_UCONV_H */
