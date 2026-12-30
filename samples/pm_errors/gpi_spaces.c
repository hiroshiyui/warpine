/* SPDX-License-Identifier: GPL-3.0-or-later */
/* gpi_spaces.c - the errors of the calls on device contexts and presentation
 * spaces, and of the ones that keep and restore a space's state. */
#include "gpi.h"

static void device_contexts(void)
{
    HDC window = WinOpenWindowDC(client), of_ps;
    HPS cached = WinGetPS(client);
    LONG caps[4];
    DEVOPENSTRUC data = { 0 };
    needs("a window's device context", window != NULLHANDLE && cached != NULLHANDLE);

    P(DevOpenDC, PMERR_INV_DC_TYPE, "a device type PM does not define", DevOpenDC(hab, 3, (PCSZ)"*", 0, NULL, NULLHANDLE) == DEV_ERROR);
    P(DevOpenDC, PMERR_INV_LENGTH_OR_COUNT, "a negative number of fields", DevOpenDC(hab, OD_MEMORY, (PCSZ)"*", -1, NULL, NULLHANDLE) == DEV_ERROR);
    P(DevOpenDC, PMERR_INV_HDC, "no such device context to be compatible with", DevOpenDC(hab, OD_MEMORY, (PCSZ)"*", 0, NULL, BAD_HDC) == DEV_ERROR);
    data.pszDriverName = (PSZ)"NOSUCH";
    P(DevOpenDC, PMERR_INV_DRIVER_NAME, "no such driver", DevOpenDC(hab, OD_INFO, (PCSZ)"*", 2, (PDEVOPENDATA)&data, NULLHANDLE) == DEV_ERROR);
    data.pszDriverName = NULL;
    data.pszLogAddress = (PSZ)"NOSUCH";
    P(DevOpenDC, PMERR_SPL_QUEUE_NOT_FOUND, "no such queue to print to", DevOpenDC(hab, OD_QUEUED, (PCSZ)"*", 1, (PDEVOPENDATA)&data, NULLHANDLE) == DEV_ERROR);
    P(DevOpenDC, PMERR_INVALID_PARAMETERS, "no memory at the open data", DevOpenDC(hab, OD_QUEUED, (PCSZ)"*", 4, (PDEVOPENDATA)NO_MEMORY, NULLHANDLE) == DEV_ERROR);

    P(DevQueryCaps, PMERR_INV_HDC, "no such device context", !DevQueryCaps(BAD_HDC, CAPS_WIDTH, 1, caps));
    P(DevQueryCaps, PMERR_INV_QUERY_ELEMENT_NO, "no such capability to start with", !DevQueryCaps(memory, 1000, 1, caps));
    P(DevQueryCaps, PMERR_INV_LENGTH_OR_COUNT, "a negative number of them", !DevQueryCaps(memory, CAPS_WIDTH, -1, caps));
    P(DevQueryCaps, PMERR_INVALID_PARAMETERS, "no memory for them", !DevQueryCaps(memory, CAPS_WIDTH, 1, NOWHERE));

    P(GpiQueryDevice, PMERR_INV_HPS, "no such space", GpiQueryDevice(BAD_HPS) == HDC_ERROR);
    of_ps = GpiQueryDevice(cached);
    P(DevCloseDC, PMERR_INV_HDC, "no such device context", DevCloseDC(BAD_HDC) == DEV_ERROR);
    P(DevCloseDC, PMERR_DC_IS_ASSOCIATED, "a space draws on it", DevCloseDC(memory) == DEV_ERROR);
    P(DevCloseDC, PMERR_NOT_CREATED_BY_DEVOPENDC, "a window's, or the one of a space that `WinGetPS` gave", DevCloseDC(window) == DEV_ERROR);
    needs("a cached space's device context stays", DevCloseDC(of_ps) == DEV_ERROR);
    P(DevQueryDeviceNames, PMERR_INV_LENGTH_OR_COUNT, "a negative number of names",
      ({ LONG names = -1, types = 0; !DevQueryDeviceNames(hab, (PCSZ)"PDF.DRV", &names, NULL, NULL, &types, NULL); }));
    P(DevQueryDeviceNames, PMERR_DRIVER_NOT_FOUND, "no such driver",
      ({ LONG names = 0, types = 0; !DevQueryDeviceNames(hab, (PCSZ)"NOSUCH.DRV", &names, NULL, NULL, &types, NULL); }));
    WinReleasePS(cached);
}

static void spaces(void)
{
    SIZEL none = { 0, 0 }, negative = { -1, 10 }, page = { 100, 100 };
    HDC free_dc = DevOpenDC(hab, OD_MEMORY, (PCSZ)"*", 0, NULL, NULLHANDLE), printer;
    HPS other, printing;
    LONG id;

    P(GpiCreatePS, PMERR_INV_OR_INCOMPAT_OPTIONS, "no units, a format PM does not define, or a micro space without a device context or with a format",
      GpiCreatePS(hab, free_dc, &none, GPIA_ASSOC) == GPI_ERROR && GpiCreatePS(hab, free_dc, &none, PU_PELS | GPIA_ASSOC | GPIT_MICRO | GPIF_LONG) == GPI_ERROR
      && GpiCreatePS(hab, free_dc, &page, PU_PELS | GPIT_MICRO) == GPI_ERROR);
    P(GpiCreatePS, PMERR_INV_HDC, "no such device context to draw on", GpiCreatePS(hab, BAD_HDC, &none, PU_PELS | GPIA_ASSOC) == GPI_ERROR);
    P(GpiCreatePS, PMERR_DC_IS_ASSOCIATED, "another space draws on it", GpiCreatePS(hab, memory, &none, PU_PELS | GPIA_ASSOC) == GPI_ERROR);
    P(GpiCreatePS, PMERR_INV_PS_SIZE, "a negative size, or none without a device context",
      GpiCreatePS(hab, free_dc, &negative, PU_PELS | GPIA_ASSOC) == GPI_ERROR && GpiCreatePS(hab, NULLHANDLE, &none, PU_PELS) == GPI_ERROR);

    other = GpiCreatePS(hab, NULLHANDLE, &page, PU_PELS);
    needs("a space without a device context", other != GPI_ERROR);
    P(GpiAssociate, PMERR_INV_HDC, "no such device context", !GpiAssociate(other, BAD_HDC));
    P(GpiAssociate, PMERR_DC_IS_ASSOCIATED, "another space draws on it", !GpiAssociate(other, memory));
    P(GpiAssociate, PMERR_PS_IS_ASSOCIATED, "the space draws on another one", !GpiAssociate(hps, free_dc));
    P(GpiAssociate, PMERR_INV_MICROPS_FUNCTION, "a micro space keeps its own", !GpiAssociate(micro, NULLHANDLE));
    GpiBeginArea(other, BA_NOBOUNDARY);
    P(GpiAssociate, PMERR_AREA_INCOMPLETE, "a warning: an open area was given up", GpiAssociate(other, free_dc));
    GpiBeginPath(other, 1);
    P(GpiAssociate, PMERR_PATH_INCOMPLETE, "a warning: an open path was given up", GpiAssociate(other, NULLHANDLE));

    P(GpiSetPS, PMERR_INV_OR_INCOMPAT_OPTIONS, "no units, or a format PM does not define", !GpiSetPS(other, &page, 0));
    P(GpiSetPS, PMERR_INV_PS_SIZE, "a negative size", !GpiSetPS(other, &negative, PU_PELS));
    printer = DevOpenDC(hab, OD_QUEUED, (PCSZ)"*", 0, NULL, NULLHANDLE);
    printing = GpiCreatePS(hab, printer, &none, PU_PELS | GPIA_ASSOC);
    needs("a printer's space", printing != GPI_ERROR);
    P(GpiSetPS, PMERR_INV_FOR_THIS_DC_TYPE, "a space that prints or records a metafile", !GpiSetPS(printing, &page, PU_PELS));
    GpiDestroyPS(printing);
    DevCloseDC(printer);
    P(GpiResetPS, PMERR_INV_RESET_OPTIONS, "an option PM does not define", !GpiResetPS(other, 0x100));

    P(GpiRestorePS, PMERR_INV_ID, "no such state was saved", !GpiRestorePS(other, 5));
    id = GpiSavePS(other);
    needs("a saved state", id != GPI_ERROR && GpiSetDrawingMode(other, DM_RETAIN) && GpiSetInitialSegmentAttrs(other, ATTR_CHAINED, ATTR_ON) && GpiOpenSegment(other, 1));
    P(GpiSavePS, PMERR_NOT_IN_DRAW_MODE, "the space keeps what is drawn", GpiSavePS(other) == GPI_ERROR);
    P(GpiRestorePS, PMERR_NOT_IN_DRAW_MODE, "the space keeps what is drawn", !GpiRestorePS(other, -1));
    GpiCloseSegment(other);
    GpiDestroyPS(other);
    P(GpiDestroyPS, PMERR_INV_HPS, "no such space", !GpiDestroyPS(other));
    P(GpiSetCp, PMERR_INV_CODEPAGE, "a code page PM does not know", !GpiSetCp(hps, 12345));
    DevCloseDC(free_dc);
}

void gpi_spaces(void)
{
    device_contexts();
    spaces();
}
