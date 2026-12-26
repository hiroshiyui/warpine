/* SPDX-License-Identifier: GPL-3.0-or-later */
/* os2/ulserrno.h - what the calls of Universal Language Support return
 * (UCONV.DLL and LIBUNI.DLL): ULS_API_ERROR_BASE plus an index. */
#ifndef WARPINE_OS2_ULSERRNO_H
#define WARPINE_OS2_ULSERRNO_H

#define ULS_SUCCESS          0
#define ULS_OTHER            0x20401
#define ULS_ILLEGALSEQUENCE  0x20402
#define ULS_MAXFILESPERPROC  0x20403
#define ULS_MAXFILES         0x20404
#define ULS_NOOP             0x20405
#define ULS_TOOMANYKBD       0x20406
#define ULS_KBDNOTFOUND      0x20407
#define ULS_BADHANDLE        0x20408
#define ULS_NODEAD           0x20409
#define ULS_NOSCAN           0x2040A
#define ULS_INVALIDSCAN      0x2040B
#define ULS_NOTIMPLEMENTED   0x2040C
#define ULS_NOMEMORY         0x2040D
#define ULS_INVALID          0x2040E
#define ULS_BADOBJECT        0x2040F
#define ULS_NOTOKEN          0x20410
#define ULS_NOMATCH          0x20411
#define ULS_BUFFERFULL       0x20412
#define ULS_RANGE            0x20413
#define ULS_UNSUPPORTED      0x20414
#define ULS_BADATTR          0x20415
#define ULS_VERSION          0x20416

#endif /* WARPINE_OS2_ULSERRNO_H */
