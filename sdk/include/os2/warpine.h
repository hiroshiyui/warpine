/* SPDX-License-Identifier: GPL-3.0-or-later */
/* os2/warpine.h - Warpine's own extensions (module WARPINE). They are not
 * OS/2 calls: a program that uses them runs on Warpine only.
 *
 * What a later Warpine keeps (ADR-0243; the reference manual's What Stays
 * the Same lists every call): the time, memory, locale and version calls,
 * asynchronous I/O, WrpNotifyHost and WrpSetWindowInputType are stable, and
 * so is what the language runtimes in every program use. Most others are
 * provisional: they may change in a minor version. A few are private, and
 * their comments say so: they are for Warpine's own Workplace Shell and
 * System Setup, and may change or go at any time. The messages WM_WRP...
 * (but WM_WRPHOSTNOTE) and MLM_WRP... and the drag formats are provisional.
 *
 * A structure that begins with its size, cb, may get members in a later
 * Warpine (ADR-0246). One a program gives is taken when it says nothing this
 * Warpine does not know, else the call fails with ERROR_INVALID_PARAMETER;
 * one Warpine fills is filled as far as cb goes, and cb is then the bytes
 * filled. */
#ifndef WARPINE_OS2_WARPINE_H
#define WARPINE_OS2_WARPINE_H

#ifdef __cplusplus
extern "C" {
#endif

/* Time past 2038: seconds since 1970-01-01 00:00 UTC in 64 bits (DosGetInfo's
 * QSV_TIME has 32), and the local DATETIME of them, years 1 to 9999.
 * WrpGetDateTime64 gives both of one reading. pdt's hundredths, weekday and
 * time zone are ignored by WrpMakeTime64, and its hundredths are 0 from
 * WrpLocalTime64. ERROR_INVALID_PARAMETER for a NULL pointer or a year
 * outside those, ERROR_TS_DATETIME for a day or time there is not. */
APIRET APIENTRY WrpTime64(PLONGLONG pllTime);
APIRET APIENTRY WrpGetDateTime64(PDATETIME pdt, PLONGLONG pllTime);
APIRET APIENTRY WrpLocalTime64(PLONGLONG pllTime, PDATETIME pdt);
APIRET APIENTRY WrpMakeTime64(PDATETIME pdt, PLONGLONG pllTime);

/* The unwind tables of a module's C++ runtime: the .eh_frame records
 * lx-link places at __EH_FRAME_BEGIN__, ending with a zero word. A
 * runtime registers its module's tables when it starts and deregisters
 * them when it ends; an unwinder that reaches another module's frame asks
 * for that module's tables by an address in its code.
 *
 * Stable, but for language runtimes only (ADR-0243): the SDK's runtime in
 * every program makes these calls. */
APIRET APIENTRY WrpRegisterUnwindTables(PVOID pBegin);
APIRET APIENTRY WrpDeregisterUnwindTables(PVOID pBegin);
APIRET APIENTRY WrpQueryUnwindTables(PVOID pCode, PVOID *ppBegin);

/* DosQueryAppType: the file is a WE program (Warpine's 64-bit format,
 * ADR-0179 / ADR-0180), besides its type (FAPPTYP_NOTWINDOWCOMPAT).
 * Warpine's own bit, above those IBM documents. */
#define WRP_FAPPTYP_WE  0x00010000

/* DosAllocMem in a WE program: the block from the reservation area past
 * 4 GB (at 512 GB and up) and nowhere else (ADR-0213 addenda). OBJ_ANY
 * alone gives memory from the high-memory pool (2.75 GB from 4 GB), and
 * from the area when the pool has no room for the block; calls take their
 * pointers in both. ERROR_NOT_ENOUGH_MEMORY where the process has no
 * area; refused with OBJ_TILE, and to a 32-bit program
 * (ERROR_INVALID_PARAMETER). Warpine's own bit, above those the memory
 * calls use. */
#define WRP_OBJ_AREA    0x40000000

/* The memory calls with 64-bit sizes (WARPINE.48 to 50, ADR-0210 addendum
 * 2026-12-20; Warpine's own calls): DosAllocMem, DosSetMem and DosQueryMem
 * take their sizes as ULONGs, so one memory object stays below 4 GB.
 * These take a size through a pointer to a ULONGLONG, at both widths; the
 * flags, the results and what each does are those of the call it is named
 * after, and the block is freed with DosFreeMem.
 *
 * WrpAllocMem(ppb, pcb, flag) allocates *pcb bytes and writes the size it
 * gave, rounded up to whole pages, back to *pcb. A size of 4 GB or more is
 * given only in a WE program's reservation area (flag with WRP_OBJ_AREA or
 * OBJ_ANY): anywhere else, and in a 32-bit program, it is ERROR_NOT_ENOUGH_MEMORY, as
 * is one larger than the area. Such an object is address space: its pages
 * take memory when committed and first touched, and what can be committed
 * at once stays bounded by the area's memory (ERROR_NOT_ENOUGH_MEMORY).
 *
 * WrpSetMem(pb, pcb, flag) is DosSetMem on *pcb bytes at pb (*pcb is only
 * read). WrpQueryMem(pb, pcb, pflag) is DosQueryMem: at most *pcb bytes
 * are looked at, and *pcb gets the size of the run of pages in one state,
 * whole where DosQueryMem's ULONG would cut a run of 4 GB or more.
 *
 * ERROR_INVALID_PARAMETER for a pointer that cannot be read or written, a
 * size of 0 for WrpAllocMem and WrpQueryMem (WrpSetMem: as DosSetMem), and
 * WrpAllocMem with ppb and pcb at one place. ERROR_INVALID_ADDRESS for a
 * block address that is no memory, WrpQueryMem's too. */
APIRET APIENTRY WrpAllocMem(PPVOID ppb, PULONGLONG pcb, ULONG flag);
APIRET APIENTRY WrpSetMem(PVOID pb, PULONGLONG pcb, ULONG flag);
APIRET APIENTRY WrpQueryMem(PVOID pb, PULONGLONG pcb, PULONG pflag);

/* Warpine's program flags (ADR-0184): `lx-link --utf8` writes a resource of
 * type WRP_RT_FLAGS, id 1, holding "WRPF" and a ULONG of these flags, which
 * the loader reads before the program runs. WRP_FLAG_UTF8: the program
 * opted in to codepage 1208 (UTF-8) as its process codepage. Warpine's own. */
#define WRP_RT_FLAGS    0x7FF0
#define WRP_FLAG_UTF8   0x0001

/* The calling thread's runtime block: WRP_RUNTIME_BLOCK_SIZE bytes, zero
 * when the thread starts, that every module of the process shares on
 * that thread (the same address on every thread). Its first two words
 * belong to the SDK's C++ runtime in a 32-bit program (the caught exceptions,
 * the uncaught count), its first four in a WE program, whose pointer takes
 * two; the others are reserved.
 *
 * Stable, but for language runtimes only (ADR-0243): the SDK's runtime in
 * every program makes this call. */
#define WRP_RUNTIME_BLOCK_SIZE  64
#define WRP_RUNTIME_CXX_WORD    0
APIRET APIENTRY WrpQueryRuntimeBlock(PULONG *ppBlock);

/* An icon of Warpine's icon library (ADR-0164: KDE's Breeze Icons) by its
 * Breeze name, such as "folder-documents" or "drive-harddisk", or of a
 * named pack by its prefix, "tango:folder" or "oxygen:folder" (ADR-0194,
 * the Tango and Oxygen themes): a new
 * pointer, 16 x 16 for cx up to 24, else 32 x 32 (0: the system's icon
 * size), for WinDrawPointer, WM_SETICON or a Workplace object's icon; free
 * it with WinDestroyPointer. NULLHANDLE (PMERR_RESOURCE_NOT_FOUND) for a
 * name the library lacks. */
HPOINTER APIENTRY WrpLoadIcon(PCSZ pszName, ULONG cx);

/* The window procedure of the built-in classes (WC_ENTRYFIELD, WC_BUTTON,
 * the frame …): what WinSubclassWindow returns for a built-in window and
 * WinQueryClassInfo gives as its class's pfnWindowProc. A subclass passes
 * the messages it does not take on to it; a program needs no name for it,
 * calling the pointer it was given. Warpine's own.
 * Private (ADR-0243): WrpBuiltinWindowProc. */
MRESULT EXPENTRY WrpBuiltinWindowProc(HWND hwnd, ULONG msg, MPARAM mp1, MPARAM mp2);

/* A Warpine Application Package's identity (ADR-0165), from its manifest
 * WAP.TOML: NUL-terminated strings, each cut to its field. szName is in
 * the process codepage; szIcon is an icon library name for WrpLoadIcon,
 * empty when the package names an icon file or none; szProgram is the
 * program's path in the package, empty for an input method engine (ADR-0215),
 * which only the desktop starts. szAssocType and szAssocFilter are the
 * file types the package claims ([file-types]), ready for a WPProgram's
 * ASSOCTYPE and ASSOCFILTER: its .TYPE values and "*.EXT" filters joined
 * by commas, in the process codepage, as many whole ones as fit (a value
 * holding ',' or ';' is left out). */
typedef struct _WRPPACKAGE {
    ULONG cb;   /* sizeof(WRPPACKAGE); on return the bytes filled */
    CHAR szId[65];
    CHAR szName[256];
    CHAR szVersion[32];
    CHAR szIcon[256];
    CHAR szProgram[260];
    CHAR szAssocType[256];
    CHAR szAssocFilter[256];
} WRPPACKAGE, *PWRPPACKAGE;

/* Package pszPackage's identity (a .WAP file on a drive). NO_ERROR;
 * ERROR_FILE_NOT_FOUND for a missing file; ERROR_BAD_FORMAT for a file
 * that is no package or has no valid manifest; ERROR_NOT_ENOUGH_MEMORY
 * for a package over 256 MB; ERROR_INVALID_PARAMETER for a NULL pointer or
 * a cb too small. */
APIRET APIENTRY WrpQueryPackage(PCSZ pszPackage, PWRPPACKAGE pPackage);

/* A new pointer holding package pszPackage's icon: the icon library's
 * icon its manifest names (16 pels for cx up to 24, else 32; 0 the system
 * icon size), or its icon file (icon-file). Free it with WinDestroyPointer.
 * NULLHANDLE (PMERR_RESOURCE_NOT_FOUND) when it names none, its icon file
 * is missing or no icon, or the file is no package. */
HPOINTER APIENTRY WrpLoadPackageIcon(PCSZ pszPackage, ULONG cx);

/* The fingerprint of the key package pszPackage is signed with, as
 * `wap verify` shows it: an OpenPGP primary key's 40 hexadecimal digits
 * in groups of four (WRP_FINGERPRINT_SIZE with its NUL), or 16 for a
 * package signed in the old format alone; into the cb-byte buffer
 * pszFingerprint; empty for an unsigned package. NO_ERROR; ERROR_BAD_FORMAT for a file that is no package or
 * whose signature does not hold; ERROR_BUFFER_OVERFLOW for a buffer too
 * small; ERROR_FILE_NOT_FOUND for a missing file; ERROR_INVALID_PARAMETER
 * for a NULL pointer. */
#define WRP_FINGERPRINT_SIZE 50
APIRET APIENTRY WrpQueryPackageSigner(PCSZ pszPackage, PSZ pszFingerprint, ULONG cb);

/* The system message bus (ADR-0166): one broker per session; programs
 * own reverse-DNS names ("org.example.viewer"), call methods of one
 * another's objects and send signals to their subscribers. Arguments and
 * results are SOM `any` values (<som.h>: a TypeCode and a pointer to the
 * value) of void, boolean, char, octet, short, unsigned short, long,
 * unsigned long, float, double, strings, sequences, structs or enums;
 * text travels as UTF-8, in the process codepage on either side. Values
 * the bus fills are SOMMalloc blocks: free them with WrpBusFreeAny.
 *
 * Errors: ERROR_INVALID_HANDLE (not open), ERROR_BROKEN_PIPE (no bus),
 * ERROR_DUP_NAME (a name owned by another), ERROR_NOT_OWNER,
 * ERROR_FILE_NOT_FOUND (no program owns the destination),
 * ERROR_ACCESS_DENIED (a package's policy), ERROR_NOT_ENOUGH_MEMORY (a
 * limit), ERROR_INVALID_PARAMETER (a malformed name, path or value),
 * ERROR_TIMEOUT, ERROR_INTERRUPT, ERROR_GEN_FAILURE (the callee answered
 * with an error, its name in pszError). */
struct any;
typedef ULONG HBUS, *PHBUS;
#define WRPBUS_CALL         1   /* WRPBUSMESSAGE.ulKind: a method call */
#define WRPBUS_SIGNAL       2   /* WRPBUSMESSAGE.ulKind: a signal */
#define WRPBUS_NAME_SIZE    256
#define WM_WRPBUS           0x0FB0  /* a call or signal arrived; mp1 the HBUS */
typedef struct _WRPBUSMESSAGE {
    ULONG cb;                           /* sizeof(WRPBUSMESSAGE); on return the bytes filled */
    ULONG ulKind;
    ULONG ulCall;                       /* a call's id, for WrpBusReply */
    CHAR  szSender[WRPBUS_NAME_SIZE];   /* the sender's unique name, ":n" */
    CHAR  szPath[WRPBUS_NAME_SIZE];
    CHAR  szInterface[WRPBUS_NAME_SIZE];
    CHAR  szMember[WRPBUS_NAME_SIZE];
    CHAR  szPackage[WRPBUS_NAME_SIZE];  /* the sender's package ID; "" outside packages */
} WRPBUSMESSAGE, *PWRPBUSMESSAGE;

/* Open the process's link to the session's bus (the same handle again
 * when it is open), close it (its names go). */
APIRET APIENTRY WrpBusOpen(PHBUS phbus);
APIRET APIENTRY WrpBusClose(HBUS hbus);
/* Own name pszName, or let it go. */
APIRET APIENTRY WrpBusRequestName(HBUS hbus, PCSZ pszName);
APIRET APIENTRY WrpBusReleaseName(HBUS hbus, PCSZ pszName);
/* Hear the signals of pszInterface from pszSender (NULL: any sender),
 * member pszMember (NULL: any member); or stop. */
APIRET APIENTRY WrpBusSubscribe(HBUS hbus, PCSZ pszSender, PCSZ pszInterface, PCSZ pszMember);
APIRET APIENTRY WrpBusUnsubscribe(HBUS hbus, PCSZ pszSender, PCSZ pszInterface, PCSZ pszMember);
/* Call pszMember of pszInterface on object pszPath of pszDestination with
 * *pArgs (NULL: none), and wait ulTimeout ms (0: 5 s; at most 60 s) for
 * the result, put in *pResult (NULL: dropped). An error answered gives
 * ERROR_GEN_FAILURE and its name in the cbError-byte pszError. */
APIRET APIENTRY WrpBusCall(HBUS hbus, PCSZ pszDestination, PCSZ pszPath, PCSZ pszInterface, PCSZ pszMember,
                           struct any *pArgs, struct any *pResult, ULONG ulTimeout, PSZ pszError, ULONG cbError);
/* Send signal pszMember of pszInterface from object pszPath. */
APIRET APIENTRY WrpBusEmit(HBUS hbus, PCSZ pszPath, PCSZ pszInterface, PCSZ pszMember, struct any *pArgs);
/* The same signal to the client owning pszDestination alone (a unique
 * name such as ":3", or a name it owns), when it subscribes to it
 * (ADR-0171 addendum): what one caller may hear and others must not. */
APIRET APIENTRY WrpBusEmitTo(HBUS hbus, PCSZ pszDestination, PCSZ pszPath, PCSZ pszInterface, PCSZ pszMember,
                             struct any *pArgs);
/* The next call or signal: ulTimeout ms (SEM_INDEFINITE_WAIT: until one
 * comes, 0: none waits; ERROR_TIMEOUT), its arguments in *pArgs;
 * ERROR_INVALID_PARAMETER for a cb too small. */
APIRET APIENTRY WrpBusGetMessage(HBUS hbus, PWRPBUSMESSAGE pMsg, struct any *pArgs, ULONG ulTimeout);
/* Answer call ulCall with *pResult (NULL: void), or with error pszName
 * (a dotted name such as "org.example.Error.Busy") and a text. */
APIRET APIENTRY WrpBusReply(HBUS hbus, ULONG ulCall, struct any *pResult);
APIRET APIENTRY WrpBusReplyError(HBUS hbus, ULONG ulCall, PCSZ pszName, PCSZ pszText);
/* Post WM_WRPBUS to hwnd when a call or signal arrives (NULLHANDLE: stop). */
APIRET APIENTRY WrpBusSetWindow(HBUS hbus, HWND hwnd);
/* Free a value the bus filled in (its blocks and TypeCode) and clear it. */
APIRET APIENTRY WrpBusFreeAny(struct any *p);
/* For a program outside packages serving a call ulCall it has not
 * answered yet (ADR-0167 step 3): what the call's caller may do with file
 * pszPath, in *pflAccess. A caller outside packages may do both; a
 * package only within its data folder and the folders its manifest
 * grants, read or written, compared by their real names on the host
 * (links followed), never in C:\WARPINE outside its data folder; a file
 * that does not exist gives 0. ERROR_ACCESS_DENIED to a package,
 * ERROR_INVALID_PARAMETER for a call not the program's to answer. */
#define WRPBUS_ACCESS_READ  0x0001
#define WRPBUS_ACCESS_WRITE 0x0002
APIRET APIENTRY WrpBusQueryCallerAccess(HBUS hbus, ULONG ulCall, PCSZ pszPath, PULONG pflAccess);

/* A notification on the host's desktop (ADR-0171, ADR-0246), from
 * "Warpine", shown for 8 s by the desktop server, or with
 * WARPINE_DESKTOP=local by the program itself. The record is zeroed but for
 * its size, its summary and what else the notification has.
 *
 * pszActions, the buttons: key and label pairs, each NUL-terminated, ended
 * by an empty string ("ok\0Open\0\0"), at most 4 pairs of at most 64
 * bytes; they need a window. When hwndNotify is one of this process's
 * windows, WM_WRPHOSTNOTE is posted to it: mp1 = ulUser, mp2 =
 * MPFROM2SHORT(WRPNOTE_ACTION, the action's number from 1) or
 * MPFROM2SHORT(WRPNOTE_CLOSED, the reason: 1 expired, 2 dismissed, 3 closed,
 * 4 undefined).
 *
 * NO_ERROR when the host showed it; ERROR_ACCESS_DENIED in a package's
 * process (packages use the Workplace Shell's org.warpine.Notifications);
 * ERROR_INVALID_PARAMETER for a NULL or empty summary and whatever else is
 * not as said here; ERROR_BUSY past 20 notifications in 10 s in the session;
 * ERROR_NOT_SUPPORTED when the host has no notification service or the
 * program has no PM desktop: the program may show it its own way;
 * ERROR_GEN_FAILURE when the host failed and it is to be shown nowhere else
 * (WARPINE_NOTIFICATIONS=host). */
typedef struct _WRPHOSTNOTE {
    ULONG     cb;           /* sizeof(WRPHOSTNOTE) */
    ULONG     fl;           /* 0 */
    PCSZ      pszSummary;   /* in the process codepage, cut at 255 characters */
    PCSZ      pszBody;      /* the same, or NULL */
    PCSZ      pszActions;   /* the buttons, or NULL */
    HPOINTER  hptrIcon;     /* an icon of this process (WrpLoadIcon,
                             * WrpLoadPackageIcon, WinLoadPointer; at most
                             * 128 pels a side), or NULLHANDLE */
    HWND      hwndNotify;   /* who hears what becomes of it, or NULLHANDLE */
    ULONG_PTR ulUser;       /* the program's, in its messages */
} WRPHOSTNOTE;
typedef WRPHOSTNOTE *PWRPHOSTNOTE;
APIRET APIENTRY WrpNotifyHost(PWRPHOSTNOTE pNote);
#define WM_WRPHOSTNOTE      0x0FB1  /* a notification's event; mp1 its ulUser */
#define WRPNOTE_ACTION      1       /* an action chosen; its number in mp2's high word */
#define WRPNOTE_CLOSED      2       /* it closed; the reason in mp2's high word */

/* Asynchronous I/O (ADR-0185, ADR-0246, Warpine's own): a queue takes
 * requests to read or write a file or pipe handle, or to receive or send on
 * a socket, carries them out while the program goes on, and gives back a
 * WRPIORESULT for each: its tag, its result (the APIRET a DosRead or
 * DosWrite would give, a socket error for WRPIO_RECV / WRPIO_SEND) and the
 * bytes moved.
 *
 * WrpIoOpenQueue: at most ulDepth (up to WRPIO_MAX_DEPTH) requests in flight
 * and results not yet collected; hevPosted (0: none) is posted at each
 * result, for DosWaitMuxWaitSem; at most 16 queues a process
 * (ERROR_TOO_MANY_HANDLES).
 *
 * WrpIoStart: starts the cReq requests at pReq, as many as the queue has
 * room for (*pcStarted; pcStarted may be NULL). A request begins with its
 * size, cb = sizeof(WRPIOREQUEST), the same in all of them. One that is not
 * well formed stops the call there with ERROR_INVALID_PARAMETER, and a write
 * whose data would bring the process's held writes past 128 MB with
 * ERROR_NOT_ENOUGH_MEMORY: *pcStarted says how many were started before it. A
 * write's data is taken by the call; a read's buffer must stay until its
 * result is collected.
 *
 * WrpIoCollect: up to cMax results, waiting up to msTimeout
 * (SEM_INDEFINITE_WAIT, SEM_IMMEDIATE_RETURN) for the first: ERROR_TIMEOUT
 * when none came, ERROR_INTERRUPT for a signal, ERROR_INVALID_HANDLE when
 * another thread closed the queue.
 *
 * WrpIoCloseQueue: cancels what is in flight; its results are dropped. */
typedef ULONG HIOQ;
typedef HIOQ *PHIOQ;
#define WRPIO_READ        1     /* read a file or pipe handle */
#define WRPIO_WRITE       2     /* write a file or pipe handle */
#define WRPIO_RECV        3     /* receive on a socket */
#define WRPIO_SEND        4     /* send on a socket */
#define WRPIO_POSITION    (-1L) /* llOffset: at the handle's position */
#define WRPIO_MAX_DEPTH   1024
typedef struct _WRPIOREQUEST {
    ULONG     cb;       /* sizeof(WRPIOREQUEST) */
    ULONG     ulOp;     /* WRPIO_* */
    ULONG     hHandle;  /* an HFILE, or a socket */
    ULONG     cbBuffer; /* up to 64 MB */
    PVOID     pBuffer;
    ULONG_PTR ulTag;    /* the program's, given back in the result */
    LONGLONG  llOffset; /* a file's offset, or WRPIO_POSITION */
} WRPIOREQUEST;
typedef WRPIOREQUEST *PWRPIOREQUEST;
typedef struct _WRPIORESULT {
    ULONG_PTR ulTag;
    ULONG     ulResult;
    ULONG     cbDone;
} WRPIORESULT;
typedef WRPIORESULT *PWRPIORESULT;
APIRET APIENTRY WrpIoOpenQueue(PHIOQ phioq, ULONG ulDepth, HEV hevPosted);
APIRET APIENTRY WrpIoStart(HIOQ hioq, PWRPIOREQUEST pReq, ULONG cReq, PULONG pcStarted);
APIRET APIENTRY WrpIoCollect(HIOQ hioq, PWRPIORESULT pRes, ULONG cMax, PULONG pcGot, ULONG msTimeout);
APIRET APIENTRY WrpIoCloseQueue(HIOQ hioq);

/* A Workplace object handle for an object of class pszClass (WARPINE.36,
 * ADR-0130 addendum): given out and recorded (the class, no saved values
 * yet) under the user profile's lock, so no other process or thread of
 * the login gives it out too. libwps's WPAbstract takes its handles here;
 * the record is the caller's to complete or destroy. NO_ERROR, or
 * ERROR_INVALID_PARAMETER for a class name that is not one, or
 * ERROR_NOT_ENOUGH_MEMORY when no handle is free. */
APIRET APIENTRY WrpWpsReserveHandle(PCSZ pszClass, PULONG phobj);

/* The Workplace Shell's desktop view (ADR-0190): frame hwndFrame of the
 * calling process stays below every other frame of the session, also when
 * it is activated; 0 gives the place up. Only the installed shell,
 * C:\WARPINE\SHELL\WPSHELL.EXE, may: ERROR_ACCESS_DENIED for any other
 * program; ERROR_INVALID_HANDLE for a window that is not one of its
 * frames. */
APIRET APIENTRY WrpSetDesktopWindow(HWND hwndFrame);

/* The OS/2 program path of the client connected to server end hpipe of a
 * named pipe, as Warpine names it (the client cannot choose it), NUL-ended
 * in pszProgram (cb bytes). ERROR_BAD_PIPE for a handle that is no pipe's
 * server end, ERROR_PIPE_NOT_CONNECTED without a client,
 * ERROR_BUFFER_OVERFLOW when it does not fit.
 * Private (ADR-0243): WrpQueryPipeClient. */
APIRET APIENTRY WrpQueryPipeClient(HPIPE hpipe, PSZ pszProgram, ULONG cb);

/* The Workplace Shell's Task Bar (ADR-0192): frame hwndFrame of the calling
 * process stays above every other frame of the session; it holds the strip
 * of the screen along edge (WRP_EDGE_*) cThickness pels thick, which the
 * session's work area leaves free. 0 gives the place up. Only the installed
 * shell may: ERROR_ACCESS_DENIED for any other program, ERROR_INVALID_HANDLE
 * for a window that is not one of its frames, ERROR_INVALID_PARAMETER for an
 * unknown edge or a strip over 256 pels.
 * Private (ADR-0243): WrpSetTaskbarWindow. */
#define WRP_EDGE_TOP    0
#define WRP_EDGE_BOTTOM 1
#define WRP_EDGE_LEFT   2
#define WRP_EDGE_RIGHT  3
APIRET APIENTRY WrpSetTaskbarWindow(HWND hwndFrame, ULONG edge, ULONG cThickness);
/* Where that Task Bar shows the button of frame hwndFrame, any program's
 * (ADR-0216): *prcl in the coordinates of the Task Bar's frame window. A
 * minimized window shrinks into it and grows out of it again. A frame has one
 * button; NULL forgets it; all go with the Task Bar. Only the installed shell
 * may, once it has a Task Bar: ERROR_ACCESS_DENIED otherwise,
 * ERROR_INVALID_HANDLE for frame 0, ERROR_INVALID_PARAMETER for an empty
 * rectangle or a coordinate below 0 or past 32767, ERROR_NOT_ENOUGH_MEMORY
 * past 128 buttons.
 * Private (ADR-0243): WrpSetTaskbarButtonRect. */
APIRET APIENTRY WrpSetTaskbarButtonRect(HWND hwndFrame, PRECTL prcl);
/* What window hwnd of this process takes of the user's input method
 * (ADR-0215), whether or not it makes input method calls (<os2im.h>):
 * WRP_INPUT_DEFAULT  as Warpine sees it: text for an entry field or MLE
 *                    that can be written in and a window that shows a text
 *                    cursor, nothing for any other
 * WRP_INPUT_NONE     nothing: every key comes as it is
 * WRP_INPUT_TEXT     text; without a text cursor it is composed on the
 *                    window's bottom line
 * WRP_INPUT_PASSWORD a password, which reaches no input method, the host's
 *                    being told
 * WRP_INPUT_DIGITS   digits only, which no input method is asked about
 * WRP_INPUT_KEYS     single keys: the input method is off until the user
 *                    switches it on for this window
 * WRP_INPUT_ADDRESS  an e-mail or web address: as for single keys, and the
 *                    keyboard on the screen has the signs of one
 * An ES_UNREADABLE entry field stays a password field.
 * ERROR_INVALID_HANDLE, ERROR_INVALID_PARAMETER. */
#define WRP_INPUT_DEFAULT  0
#define WRP_INPUT_NONE     1
#define WRP_INPUT_TEXT     2
#define WRP_INPUT_PASSWORD 3
#define WRP_INPUT_DIGITS   4
#define WRP_INPUT_KEYS     5
#define WRP_INPUT_ADDRESS  6
APIRET APIENTRY WrpSetWindowInputType(HWND hwnd, ULONG ulType);
/* Icon resource idIcon of module pszModule (a module name, searched for as
 * DosLoadModule searches, or a path, inside a .WAP too) as a new pointer,
 * read from the module's file without loading it; idIcon 0: its first icon
 * resource, the one a program file shows; NULLHANDLE when there is none.
 * Freed with WinDestroyPointer (WARPINE.40; the Workplace Shell's
 * ICONRESOURCE=id,module, ADR-0170 addendum). */
HPOINTER APIENTRY WrpLoadModuleIcon(PCSZ pszModule, ULONG idIcon);
/* Posted to the Task Bar's window when the session's switch list changed
 * (an entry added, changed or removed): read it again. */
#define WM_WRPSWITCHCHANGED 0x0FB2
/* Posted to the Task Bar's window for Ctrl+Esc (or a system menu's Window
 * list) in any program of the session: show the Window List. Without a
 * Task Bar, or from a package's program, the program shows its own. */
#define WM_WRPWINDOWLIST    0x0FB6
/* 0x0FB7: the Workplace Shell classes' own (a view whose object was freed
 * on another thread closes on its own thread; libwps, wpsint.h). */

/* An MLE's undo history (ADR-0174), messages to a WC_MLE. With one level,
 * the default, MLM_UNDO undoes the last change and undoing again redoes it,
 * as on OS/2. MLM_WRPSETUNDOLEVELS (mp1 the levels, 1 to 1000) keeps that
 * many changes: MLM_UNDO then steps back one at a time, MLM_WRPREDO steps
 * forward again (TRUE when it did), MLM_WRPQUERYREDO tells whether it can,
 * and a new change ends what could be redone. It returns the levels before;
 * MLM_WRPQUERYUNDOLEVELS gives them. The history keeps at most 64 MB of
 * text; the oldest changes go first. */
#define MLM_WRPSETUNDOLEVELS   0x0FB2
#define MLM_WRPQUERYUNDOLEVELS 0x0FB3
#define MLM_WRPREDO            0x0FB4
#define MLM_WRPQUERYREDO       0x0FB5

/* The return address of an exception handler Warpine calls (ADR-0110).
 * An unwinder that reaches it steps from the handler into the context the
 * handler was called for: its arguments are the report record, the
 * registration record and the CONTEXTRECORD. So a C++ exception thrown in
 * an OS/2 exception handler unwinds the frames of the code that trapped,
 * running their destructors, to a catch above it. */
#define XCPT_RET_TRAP  0x010003FDUL

/* The return address of the other calls Warpine makes into a program: its
 * window procedures, hooks and the like (ADR-0207). A program's unwinder
 * that reaches it asks WrpQueryCallbackCaller for the frame that
 * called the API the call was made from, its return address and stack
 * pointer, and goes on there; in its cleanup phase it tells Warpine with
 * WrpLeaveCallback that the program leaves the call and every call made
 * inside it, as if the API had returned. Both take the CFA of the frame
 * that returns to CALLBACK_RET_TRAP: the stack pointer just past it, matched
 * exactly against the calls Warpine made. They
 * answer ERROR_NOT_SUPPORTED for a call an exception cannot leave (its API
 * has work left: a dialog's loop, owner drawing),
 * ERROR_INVALID_PARAMETER when no call is there. WE programs make them
 * too (round nine follow-ups): their code and stacks lie below 4 GB, so the
 * values are 32-bit at both widths, and ERROR_NOT_SUPPORTED answers one
 * that is not.
 *
 * Stable, but for language runtimes only (ADR-0243): the SDK's runtime in
 * every program makes these calls. */
#define CALLBACK_RET_TRAP  0x010003FEUL
APIRET APIENTRY WrpQueryCallbackCaller(ULONG ulCfa, PULONG pulEip, PULONG pulEsp);
APIRET APIENTRY WrpLeaveCallback(ULONG ulCfa);

/* The user's locale by aspect (ADR-0233, Warpine's own calls): a language
 * and a region are two choices, and each category may be a third.
 *
 * WrpSetSessionLocale gives the session what System Setup saved, all at
 * once: COUNTRY=, LANG= and LC_...= as in CONFIG.SYS, ';' between two, at
 * most 256 bytes ("COUNTRY=JP;LANG=zh_TW"; COUNTRY= takes ISO 3166's two
 * letters too). It replaces what was set before. This program has it at
 * once, every other from its next message, and those started later too;
 * they keep their code page. ERROR_INVALID_PARAMETER when a part of it is
 * unknown, and nothing changes; ERROR_ACCESS_DENIED in a package's
 * process.
 *
 * WrpQueryLocale gives the locale ("zh_TW") of category WRP_LC_* now: a
 * program may load its texts again when it changes. LANG and LC_... in its
 * environment are those it started with. ERROR_BUFFER_OVERFLOW when cb is
 * too small.
 *
 * WrpQueryLocaleInfo gives what DosQueryCtryInfo would after
 * WrpSetSessionLocale(pszLocale), or gives now when pszLocale is NULL, in
 * code page ulCodePage (0: the process's), and changes nothing; cb is
 * sizeof(COUNTRYINFO), else ERROR_INVALID_PARAMETER.
 *
 * Private (ADR-0243): WrpSetSessionLocale, WrpQueryLocaleInfo. */
#define WRP_LC_MESSAGES  0
#define WRP_LC_CTYPE     1
#define WRP_LC_COLLATE   2
#define WRP_LC_TIME      3
#define WRP_LC_MONETARY  4
#define WRP_LC_NUMERIC   5
#define WRP_LOCALE_MAX   257    /* a buffer for WrpSetSessionLocale's text */
APIRET APIENTRY WrpSetSessionLocale(PCSZ pszLocale);
APIRET APIENTRY WrpQueryLocale(ULONG ulCategory, PSZ pszName, ULONG cb);
APIRET APIENTRY WrpQueryLocaleInfo(PCSZ pszLocale, ULONG ulCodePage, PCOUNTRYINFO pInfo, ULONG cb);

/* The languages the user wants this program's texts in, best first, with a
 * ':' between two ("zh_TW:ja_JP:en_US"; ADR-0236, Warpine's own call): those
 * of its environment as it started (LANG, LC_MESSAGES, LANGUAGE).
 *
 * With pszOffered, the languages the program has, listed the same way
 * ("en:ja:zh_TW"), it gives those of them that the user reads, in the
 * user's order and as pszOffered writes them; an empty string when there is
 * none. A program takes each text in the first of them it has it in, and
 * needs no comparing of names of its own ("en" is right for "en_GB", "zh"
 * is not for "zh_TW").
 *
 * Texts in string tables, menus, dialogs and message files need no call:
 * Warpine finds their translations in the program's LANG folder.
 *
 * ERROR_INVALID_PARAMETER for a bad pointer or a pszOffered longer than
 * WRP_LANGUAGES_MAX - 1, ERROR_BUFFER_OVERFLOW when cb is too small. */
#define WRP_LANGUAGES_MAX  1024    /* a buffer that always suffices */
APIRET APIENTRY WrpQueryLanguages(PCSZ pszOffered, PSZ pszLanguages, ULONG cb);

/* Which Warpine this is (WARPINE.61, ADR-0245; Warpine's own call): version
 * 1.2.3 is ulMajor 1, ulMinor 2 and ulPatch 3. The caller sets cb to
 * sizeof( WRPVERSION ); Warpine fills what that holds and it knows, and sets
 * cb to the bytes it filled. A later Warpine may add fields at the end.
 *
 * It is for an About box or a report. Whether a call is there is asked with
 * DosQueryProcAddr, which finds no call that Warpine lacks.
 *
 * ERROR_INVALID_PARAMETER for a bad pointer or a cb without room for
 * ulMajor. DosQuerySysInfo gives the version of OS/2 that Warpine is
 * compatible with. */
typedef struct _WRPVERSION {
    ULONG cb;
    ULONG ulMajor;
    ULONG ulMinor;
    ULONG ulPatch;
} WRPVERSION, *PWRPVERSION;
APIRET APIENTRY WrpQueryVersion(PWRPVERSION pver);

/* A routine the calling thread runs when it ends (WARPINE.67, ADR-0248;
 * Warpine's own call): pfn( pArg ), once. What a language's runtime needs to
 * destroy a thread's objects.
 *
 * A thread that returns from its function, or calls DosExit( EXIT_THREAD ),
 * runs its routines, the newest first, each from the start of its stack,
 * while it still has its message queue and its other resources; if it is the
 * process's last, before the exit list. One may add another. They do not run
 * when DosKillThread ends the thread, nor when the process ends: DosExitList
 * is for that. Routines in a DLL that is freed are forgotten.
 *
 * ERROR_INVALID_PARAMETER for a routine at address 0,
 * ERROR_NOT_ENOUGH_MEMORY with 1024 of them waiting. */
typedef VOID APIENTRY FNTHREADEND(PVOID pArg);
typedef FNTHREADEND *PFNTHREADEND;
APIRET APIENTRY WrpAtThreadEnd(PFNTHREADEND pfn, PVOID pArg);

/* What the host's settings give of the locale (ADR-0225, Warpine's own
 * call): WRP_HOST_COUNTRY, WRP_HOST_CODEPAGE and WRP_HOST_LANGUAGE, whose
 * COUNTRY=, CODEPAGE= and SET LANG= in C:\CONFIG.SYS then have no effect;
 * WRP_HOST_ASPECTS for a SET LC_...= or several; and
 * WRP_HOST_ENGINE for the input method engine, which stands above those the
 * user profile names.
 * Private (ADR-0243): WrpQueryHostLocale. */
#define WRP_HOST_COUNTRY   0x00000001
#define WRP_HOST_CODEPAGE  0x00000002
#define WRP_HOST_ENGINE    0x00000004
#define WRP_HOST_LANGUAGE  0x00000008
#define WRP_HOST_ASPECTS   0x00000010  /* dates, money, numbers or sorting, alone */
ULONG  APIENTRY WrpQueryHostLocale(VOID);

/* The user's input methods (ADR-0215 stage 5, Warpine's own calls). They
 * are in the user profile, application WRP_INPUT_APP:
 *   WRP_INPUT_ENGINES  the engines' package IDs in their order, ';' between
 *                      two, WRP_INPUT_HOST for the host's input method;
 *                      none is the host's alone;
 *   WRP_INPUT_NEXTKEY  the keys that go to the next: "CTRL+SHIFT" (the
 *                      usual), "CTRL+SHIFT+SPACE" or "NONE";
 *   WRP_INPUT_BAR      the input bar: "FLOATING" beside the text (the
 *                      usual), "DOCKED" in the Task Bar or "HIDDEN".
 * WrpApplyInputMethods makes the session use what is there now, the first
 * at once. WrpClearEngineData deletes what engine pszPackageID learned; one
 * that runs starts again with nothing. Both are ERROR_ACCESS_DENIED in a
 * package's process and ERROR_NOT_SUPPORTED without a shared desktop.
 * WrpQueryEngineLanguages gives the languages of the engine in package file
 * pszPackage, ", " between two; ERROR_NOT_SUPPORTED when it is no engine.
 * Private (ADR-0243): WrpApplyInputMethods, WrpClearEngineData,
 * WrpQueryEngineLanguages. */
#define WRP_INPUT_APP      "Warpine_Input"
#define WRP_INPUT_ENGINES  "Engines"
#define WRP_INPUT_NEXTKEY  "NextKey"
#define WRP_INPUT_BAR      "Bar"
#define WRP_INPUT_HOST     "host"
APIRET APIENTRY WrpApplyInputMethods(VOID);
APIRET APIENTRY WrpClearEngineData(PCSZ pszPackageID);
APIRET APIENTRY WrpQueryEngineLanguages(PCSZ pszPackage, PSZ pszLanguages, ULONG cb);

/* The file portal's grant (ADR-0211 decision 3, Warpine's own call): the
 * Workplace Shell records that the user picked file pszFile (fully
 * qualified) for package pszPackage, in the permission store outside
 * every package's reach; the package's process may then open it, to
 * write too with WRP_GRANT_WRITE, in its later runs too with
 * WRP_GRANT_KEEP. Only the installed Shell may call it
 * (ERROR_ACCESS_DENIED); ERROR_INVALID_PARAMETER for a name that is no
 * file's, no package ID, or a file of C:\OS2 or C:\WARPINE.
 * Private (ADR-0243): WrpGrantFile.
 *
 * WRP_FDS_KEEPBOX in a FILEDLG's fl adds a check box, WRP_DID_KEEP_CB,
 * to the standard file dialog: "Keep for this program's next runs". */
#define WRP_GRANT_WRITE  0x00000001
#define WRP_GRANT_KEEP   0x00000002
#define WRP_FDS_KEEPBOX  0x40000000
#define WRP_DID_KEEP_CB  0x7F02
APIRET APIENTRY WrpGrantFile(PCSZ pszPackage, PCSZ pszFile, ULONG fl);

/* In a FILEDLG's fl (ADR-0218, Warpine's own): WRP_FDS_READONLYBOX gives an
 * Open dialog the check box DID_READ_ONLY, "Open as read-only".
 * WRP_FDS_READONLY is its state: set, the box starts checked; OK and Apply
 * set or clear it in fl. The program opens the file accordingly: the dialog
 * opens nothing. A Save As dialog has no such box, nor has the one the
 * Workplace Shell shows for a package: fl then stays as it was. */
#define WRP_FDS_READONLYBOX  0x20000000
#define WRP_FDS_READONLY     0x10000000

/* What System Setup shows of package file pszPackage beside its
 * manifest's grants (ADR-0211 decisions 4 and 5, Warpine's own call), as
 * lines of text ending in \n: "dangerous NAME" for each dangerous grant
 * it asks for, with " (allowed)" once the user allowed it; "deny GRANT"
 * and "allow GRANT" for the overrides of the host's settings (warpine
 * --settings deny-grant / allow-grant); then "keep rw|ro FILE" and "once
 * rw|ro FILE" for the files granted through the file portal, kept or for
 * the run going. An empty string when there are none.
 * ERROR_ACCESS_DENIED in a package's process, ERROR_BAD_FORMAT for a file
 * that is no package, ERROR_BUFFER_OVERFLOW when cbBuf is too small. The
 * settings are those this program started with.
 * Private (ADR-0243): WrpQueryPackageGrants. */
APIRET APIENTRY WrpQueryPackageGrants(PCSZ pszPackage, PSZ pszBuf, ULONG cbBuf);

/* A wallpaper behind a window (ADR-0208): Warpine's presentation
 * parameter WRP_PP_BACKGROUNDIMAGE, set with WinSetPresParam and inherited
 * as PP_BACKGROUNDCOLOR is. Its value is a WRPBACKGROUND of
 * WRPBACKGROUND_SIZE(szFile): a mode, a scale for WRP_BG_SCALED (1 to
 * WRP_BG_MAX_SCALE; 0 is 1) and the picture's path, a PNG or a .BMP, read
 * through the drives (at most 16 MB; one that cannot be read leaves the
 * background colour alone). The built-in controls, dialogs and a frame's
 * WM_ERASEBACKGROUND fill draw it over their background colour: a window
 * holding it lays it over its own rectangle, one inheriting it over its
 * frame's or dialog's; entry fields, list boxes, MLEs and containers take
 * only their own. Text drawn over a chosen background or wallpaper is held
 * to WCAG 2.2's contrast: a default colour turns black or white, a chosen
 * one is kept and outlined. The modes 0 to 2 are wpSetFldrBackground's. */
#define WRP_PP_BACKGROUNDIMAGE  0x7F00
#define WRP_BG_NORMAL           0
#define WRP_BG_TILED            1
#define WRP_BG_SCALED           2
#define WRP_BG_FILL             3
#define WRP_BG_MAX_SCALE        16
typedef struct _WRPBACKGROUND {
    ULONG ulMode;
    ULONG ulScale;
    CHAR  szFile[CCHMAXPATH];
} WRPBACKGROUND, *PWRPBACKGROUND;
#define WRPBACKGROUND_SIZE( psz )  ( 2 * sizeof( ULONG ) + strlen( psz ) + 1 )

/* A user's choice from the Workplace Shell's Color and Wallpaper Palettes
 * (ADR-0208, Warpine's own): a drag of one item rendered as
 * <DRM_WRPPRESPARAM,DRF_WRPCOLOR> (source name "#RRGGBB") or
 * <DRM_WRPPRESPARAM,DRF_WRPWALLPAPER> ("mode,scale,path"), either "DEFAULT"
 * for the window's own attribute removed, which Warpine applies to the
 * window it is dropped on (with Ctrl, a colour for its text) before its
 * procedure sees it, and keeps for the program in the user profile
 * (WrpPM:PresParams). WM_WRPAPPLYPALETTE does the same without a drag:
 * mp1 a string handle (DrgAddStrHandle) of "FORMAT|VALUE", mp2
 * WRP_PALETTE_FOREGROUND for the text's colour. */
#define WRP_DRM_PRESPARAM       "DRM_WRPPRESPARAM"
#define WRP_DRF_COLOR           "DRF_WRPCOLOR"
#define WRP_DRF_WALLPAPER       "DRF_WRPWALLPAPER"
#define WM_WRPAPPLYPALETTE      0x0FB8
#define WRP_PALETTE_FOREGROUND  1

#ifdef __cplusplus
}
#endif

#endif
