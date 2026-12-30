/* SPDX-License-Identifier: GPL-3.0-or-later */
/* printing.c - the errors of the calls on printers: the spooler's, which
 * answers those of its queries, and a printer's device context. */
#include <string.h>
#include "pm_errors.h"

#define BAD_SPOOL ((HSPL)BAD)
#define BAD_HDC   ((HDC)BAD)
/* The queue, the driver and its device. */
#define QUEUE  "PDF"
#define DRIVER ((PCSZ)"PDF")
#define NO_LEVEL 99

static CHAR room[400];
/* Job properties whose driver is nobody's. */
static struct { DRIVDATA head; CHAR more[16]; } foreign;

static void spooler(void)
{
    CHAR queue[] = QUEUE, other[] = "PRINTQ", driver[] = "PDF", no_driver[] = "PSCRIPT", standard[] = "PM_Q_STD";
    PSZ data[4] = { (PSZ)other, (PSZ)driver, NULL, NULL };
    HSPL spool;

    P(SplQmOpen, PMERR_SPL_INV_LENGTH_OR_COUNT, "open data of no fields", SplQmOpen((PCSZ)"*", 0, data) == SPL_ERROR);
    P(SplQmOpen, PMERR_INVALID_PARM, "no open data", SplQmOpen((PCSZ)"*", 4, NULL) == SPL_ERROR);
    P(SplQmOpen, PMERR_SPL_QUEUE_NOT_FOUND, "no such queue", SplQmOpen((PCSZ)"*", 4, data) == SPL_ERROR);
    data[0] = (PSZ)queue;
    data[1] = (PSZ)no_driver;
    P(SplQmOpen, PMERR_INV_DRIVER_NAME, "no such driver", SplQmOpen((PCSZ)"*", 4, data) == SPL_ERROR);
    data[1] = (PSZ)driver;
    data[2] = (PSZ)&foreign;
    P(SplQmOpen, PMERR_INV_DRIVER_DATA, "another driver's job properties", SplQmOpen((PCSZ)"*", 4, data) == SPL_ERROR);
    data[2] = NULL;
    data[3] = (PSZ)standard;
    P(SplQmOpen, PMERR_SPL_INV_DATATYPE, "the spooler's own format", SplQmOpen((PCSZ)"*", 4, data) == SPL_ERROR);
    data[3] = NULL;

    P(SplQmStartDoc, PMERR_SPL_INV_HSPL, "no such spooler handle", !SplQmStartDoc(BAD_SPOOL, NULL));
    P(SplQmWrite, PMERR_SPL_INV_HSPL, "no such spooler handle", !SplQmWrite(BAD_SPOOL, 4, room));
    P(SplQmEndDoc, PMERR_SPL_INV_HSPL, "no such spooler handle", SplQmEndDoc(BAD_SPOOL) == SPL_ERROR);
    P(SplQmAbortDoc, PMERR_SPL_INV_HSPL, "no such spooler handle", !SplQmAbortDoc(BAD_SPOOL));
    P(SplQmAbort, PMERR_SPL_INV_HSPL, "no such spooler handle", !SplQmAbort(BAD_SPOOL));
    P(SplQmClose, PMERR_SPL_INV_HSPL, "no such spooler handle", !SplQmClose(BAD_SPOOL));

    spool = SplQmOpen((PCSZ)"*", 4, data);
    needs("the queue", spool != SPL_ERROR);
    P(SplQmWrite, PMERR_STARTDOC_NOT_ISSUED, "no document has begun", !SplQmWrite(spool, 4, room));
    P(SplQmEndDoc, PMERR_STARTDOC_NOT_ISSUED, "no document has begun", SplQmEndDoc(spool) == SPL_ERROR);
    P(SplQmAbortDoc, PMERR_STARTDOC_NOT_ISSUED, "no document has begun", !SplQmAbortDoc(spool));
    needs("a document", SplQmStartDoc(spool, (PCSZ)"pm_errors"));
    P(SplQmStartDoc, PMERR_ENDDOC_NOT_ISSUED, "a document has begun", !SplQmStartDoc(spool, NULL));
    P(SplQmClose, PMERR_ENDDOC_NOT_ISSUED, "a document has begun", !SplQmClose(spool));
    P(SplQmWrite, PMERR_SPL_INV_LENGTH_OR_COUNT, "no bytes of it", !SplQmWrite(spool, 0, room));
    P(SplQmWrite, PMERR_INVALID_PARM, "no data", !SplQmWrite(spool, 4, NULL));
    P(SplQmEndDoc, PMERR_SPL_NO_DATA, "nothing was written", SplQmEndDoc(spool) == SPL_ERROR);
    SplQmAbort(spool);
}

/* The queries of lists: all of them take the same places. */
#define ENUM(call, level) do { \
    R(call, ERROR_INVALID_LEVEL, "no such level", call(NULL, NO_LEVEL, room, sizeof room, &returned, &there, &needed, NULL)); \
    R(call, ERROR_INVALID_PARAMETER, "no memory for the answer", call(NULL, level, nothing, sizeof room, &returned, &there, &needed, NULL)); \
    R(call, NERR_BufTooSmall, "no room for a record", call(NULL, level, room, 0, &returned, &there, &needed, NULL)); \
    R(call, NERR_InvalidComputer, "another computer", call(elsewhere, level, room, sizeof room, &returned, &there, &needed, NULL)); \
} while (0)
#define SHORT_OF(call, level) do { \
    call(NULL, level, room, 0, &returned, &there, &needed, NULL); \
    R(call, ERROR_MORE_DATA, "too little room", call(NULL, level, room, needed - 1, &returned, &there, &needed, NULL)); \
} while (0)
#define QUERY(call, level) do { \
    R(call, ERROR_INVALID_LEVEL, "no such level", call(NULL, name, NO_LEVEL, room, sizeof room, &needed)); \
    R(call, ERROR_INVALID_PARAMETER, "no memory for the answer", call(NULL, name, level, nothing, sizeof room, &needed)); \
    R(call, NERR_BufTooSmall, "no room for the record", call(NULL, name, level, room, 0, &needed)); \
    R(call, ERROR_MORE_DATA, "too little room", call(NULL, name, level, room, needed - 1, &needed)); \
    R(call, NERR_InvalidComputer, "another computer", call(elsewhere, name, level, room, sizeof room, &needed)); \
} while (0)

static void queries(void)
{
    PCSZ elsewhere = (PCSZ)"\\\\SERVER", name = (PCSZ)QUEUE;
    ULONG returned, there, needed;

    ENUM(SplEnumQueue, 3);
    ENUM(SplEnumPort, 1);
    ENUM(SplEnumDevice, 3);
    ENUM(SplEnumDriver, 0);
    ENUM(SplEnumQueueProcessor, 0);
    SHORT_OF(SplEnumQueue, 3);
    SHORT_OF(SplEnumPort, 1);
    SHORT_OF(SplEnumDevice, 3);
#define SplEnumPrinter(computer, level, buffer, size, returned, there, needed, reserved) \
        (SplEnumPrinter)(computer, level, SPL_PR_QUEUE, buffer, size, returned, there, needed, reserved)
    ENUM(SplEnumPrinter, 0);
    SHORT_OF(SplEnumPrinter, 0);
#undef SplEnumPrinter
    QUERY(SplQueryQueue, 3);
    QUERY(SplQueryDevice, 3);
    R(SplQueryQueue, NERR_QNotFound, "no such queue", SplQueryQueue(NULL, (PCSZ)"PRINTQ", 3, room, sizeof room, &needed));
    R(SplQueryDevice, NERR_DestNotFound, "no such device", SplQueryDevice(NULL, (PCSZ)"PRINTQ", 3, room, sizeof room, &needed));
}

static void device(void)
{
    CHAR queue[] = QUEUE, driver[] = "PDF";
    DEVOPENSTRUC open = { 0 };
    HDC printer;

    P(DevPostDeviceModes, PMERR_DRIVER_NOT_FOUND, "no such driver", DevPostDeviceModes(hab, NULL, (PCSZ)"PSCRIPT", NULL, NULL, DPDM_QUERYJOBPROP) == DPDM_ERROR);
    P(DevPostDeviceModes, PMERR_INV_DEVICE_NAME, "no such device of the driver's", DevPostDeviceModes(hab, NULL, DRIVER, (PCSZ)"LaserWriter", NULL, DPDM_QUERYJOBPROP) == DPDM_ERROR);
    P(DevPostDeviceModes, PMERR_INVALID_PARAMETERS, "no such option", DevPostDeviceModes(hab, NULL, DRIVER, NULL, NULL, 77) == DPDM_ERROR);
    P(DevPostDeviceModes, PMERR_INV_DRIVER_DATA, "another driver's job properties", DevPostDeviceModes(hab, &foreign.head, DRIVER, NULL, NULL, DPDM_POSTJOBPROP) == DPDM_ERROR);

    open.pszLogAddress = (PSZ)queue;
    open.pszDriverName = (PSZ)driver;
    printer = DevOpenDC(hab, OD_QUEUED, (PCSZ)"*", 2, (PDEVOPENDATA)&open, NULLHANDLE);
    needs("a printer", printer != DEV_ERROR);
    P(DevEscape, PMERR_INV_HDC, "no such device context", DevEscape(BAD_HDC, DEVESC_NEWFRAME, 0, NULL, NULL, NULL) == DEVESC_ERROR);
    P(DevEscape, PMERR_INV_ESC_CODE, "a code past 65535", DevEscape(printer, 65536, 0, NULL, NULL, NULL) == DEVESC_ERROR);
    P(DevEscape, PMERR_ESC_CODE_NOT_SUPPORTED, "one the printer does not have", DevEscape(printer, DEVESC_DRAFTMODE, 0, NULL, NULL, NULL) == DEVESC_NOTIMPLEMENTED);
    P(DevEscape, PMERR_INV_LENGTH_OR_COUNT, "a negative count", DevEscape(printer, DEVESC_RAWDATA, -1, (PBYTE)room, NULL, NULL) == DEVESC_ERROR);
    P(DevEscape, PMERR_INV_ESCAPE_DATA, "data that cannot be read", DevEscape(printer, DEVESC_RAWDATA, 4, NULL, NULL, NULL) == DEVESC_ERROR);
    P(DevQueryHardcopyCaps, PMERR_INV_HDC, "no such device context", DevQueryHardcopyCaps(BAD_HDC, 0, 0, NULL) == DQHC_ERROR);
    P(DevQueryHardcopyCaps, PMERR_INV_FORMS_CODE, "no such form", DevQueryHardcopyCaps(printer, 1000, 1, (PHCINFO)room) == DQHC_ERROR);
    P(DevQueryHardcopyCaps, PMERR_INV_LENGTH_OR_COUNT, "a negative number of forms", DevQueryHardcopyCaps(printer, 0, -1, (PHCINFO)room) == DQHC_ERROR);
    DevCloseDC(printer);
}

void printing(void)
{
    foreign.head.cb = sizeof foreign;
    strcpy(foreign.head.szDeviceName, "Another");
    spooler();
    queries();
    device();
}

void printing_without_queue(void)
{
    DRIVDATA props = { 0 };

    props.cb = sizeof props;
    P(DevPostDeviceModes, PMERR_NO_MSG_QUEUE, "a thread without a queue", DevPostDeviceModes(hab, &props, DRIVER, NULL, NULL, DPDM_POSTJOBPROP) == DPDM_ERROR);
}
