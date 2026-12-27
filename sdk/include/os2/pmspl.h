/* SPDX-License-Identifier: GPL-3.0-or-later */
/* os2/pmspl.h - the spooler's queue manager calls (PMSPL) (ADR-0100),
 * declared from IBM's PM Programming Reference. Included by pm.h.
 * The SplEnum* / SplQuery* calls are in os2/pmctl.h, the records they
 * give here (ADR-0238). */
#ifndef WARPINE_OS2_PMSPL_H
#define WARPINE_OS2_PMSPL_H

#ifdef __cplusplus
extern "C" {
#endif

typedef LHANDLE HSPL;
typedef PSZ *PQMOPENDATA;
#define SPL_ERROR 0L

/* ── What the enumerations and queries give ─────────────────────────── */

/* The longest names, without their NUL. */
#define PDLEN                 8   /* a port, a print device */
#define QNLEN                12   /* a queue, a queue processor */
#define DRIV_NAME_SIZE        8   /* a presentation driver */
#define DRIV_DEVICENAME_SIZE 31   /* a driver's device */
#define PRINTERNAME_SIZE     32
#define FORMNAME_SIZE        31

#pragma pack(push, 4)
/* A queue: levels 3, and 4 and 7 (which add its jobs); level 6 with the two
 * remote names. Level 5 is a PSZ, the queue's name. */
typedef struct _PRQINFO3 {
    PSZ       pszName;
    USHORT    uPriority;
    USHORT    uStartTime;     /* minutes past midnight */
    USHORT    uUntilTime;
    USHORT    fsType;         /* PRQ3_TYPE_* */
    PSZ       pszSepFile;
    PSZ       pszPrProc;
    PSZ       pszParms;
    PSZ       pszComment;
    USHORT    fsStatus;       /* PRQ3_PAUSED, PRQ3_PENDING */
    USHORT    cJobs;
    PSZ       pszPrinters;
    PSZ       pszDriverName;  /* "DRIVER.Device" */
    PDRIVDATA pDriverData;
} PRQINFO3, *PPRQINFO3;

typedef struct _PRQINFO6 {
    PSZ       pszName;
    USHORT    uPriority;
    USHORT    uStartTime;
    USHORT    uUntilTime;
    USHORT    fsType;
    PSZ       pszSepFile;
    PSZ       pszPrProc;
    PSZ       pszParms;
    PSZ       pszComment;
    USHORT    fsStatus;
    USHORT    cJobs;
    PSZ       pszPrinters;
    PSZ       pszDriverName;
    PDRIVDATA pDriverData;
    PSZ       pszRemoteComputerName;
    PSZ       pszRemoteQueueName;
} PRQINFO6, *PPRQINFO6;

/* A print device: level 3. Level 0 is its port's name, level 2 a PSZ. */
typedef struct _PRDINFO3 {
    PSZ    pszPrinterName;
    PSZ    pszUserName;
    PSZ    pszLogAddr;
    USHORT uJobId;
    USHORT fsStatus;
    PSZ    pszStatus;
    PSZ    pszComment;
    PSZ    pszDrivers;
    USHORT time;
    USHORT usTimeOut;
} PRDINFO3, *PPRDINFO3;

/* SplEnumPrinter's: level 0. */
typedef struct _PRINTERINFO {
    ULONG flType;             /* SPL_PR_* */
    PSZ   pszComputerName;    /* NULL: this one */
    PSZ   pszPrintDestinationName;
    PSZ   pszDescription;
    PSZ   pszLocalName;
} PRINTERINFO, *PPRINTERINFO;

/* A port: level 1. Level 0 is its name. */
typedef struct _PRPORTINFO1 {
    PSZ pszPortName;
    PSZ pszPortDriverName;
    PSZ pszPortDriverPathName;
} PRPORTINFO1, *PPRPORTINFO1;
#pragma pack(pop)

typedef struct _PRPORTINFO {
    CHAR szPortName[PDLEN + 1];
} PRPORTINFO, *PPRPORTINFO;

/* A presentation driver: one name, DRIVER.DEVICE. */
typedef struct _PRDRIVINFO {
    CHAR szDrivName[DRIV_NAME_SIZE + 1 + DRIV_DEVICENAME_SIZE + 1];
} PRDRIVINFO, *PPRDRIVINFO;

typedef struct _PRQPROCINFO {
    CHAR szQProcName[QNLEN + 1];
} PRQPROCINFO, *PPRQPROCINFO;

#define PRQ_MAX_PRIORITY     1
#define PRQ_DEF_PRIORITY     5
#define PRQ_MIN_PRIORITY     9
#define PRQ_NO_PRIORITY      0
#define PRQ3_PAUSED          0x1
#define PRQ3_PENDING         0x2
#define PRQ3_TYPE_RAW        0x0001
#define PRQ3_TYPE_BYPASS     0x0002
#define PRQ3_TYPE_APPDEFAULT 0x0004   /* the default queue */

HSPL    APIENTRY SplQmOpen(PCSZ pszToken, LONG lCount, PQMOPENDATA pqmdopData);
BOOL    APIENTRY SplQmStartDoc(HSPL hspl, PCSZ pszDocName);
ULONG   APIENTRY SplQmEndDoc(HSPL hspl);
BOOL    APIENTRY SplQmWrite(HSPL hspl, LONG lCount, PVOID pData);
BOOL    APIENTRY SplQmAbort(HSPL hspl);
BOOL    APIENTRY SplQmAbortDoc(HSPL hspl);
BOOL    APIENTRY SplQmClose(HSPL hspl);

#ifdef __cplusplus
}
#endif

#endif /* WARPINE_OS2_PMSPL_H */
