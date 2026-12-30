/* SPDX-License-Identifier: GPL-3.0-or-later */
/* gpi_metafiles.c - the errors of the calls on metafiles. */
#include "gpi.h"

HMF a_metafile(void)
{
    SIZEL none = { 0, 0 };
    HDC hdc = DevOpenDC(hab, OD_METAFILE, (PCSZ)"*", 0, NULL, NULLHANDLE);
    HPS on = GpiCreatePS(hab, hdc, &none, PU_PELS | GPIA_ASSOC);
    RECTL rcl;
    needs("a space that records", on != NULLHANDLE);
    GpiMove(on, &origin);
    GpiLine(on, &some_points[2]);
    needs("a metafile's space", GpiQueryClipBox(on, &rcl) != RGN_ERROR && GpiAssociate(on, NULLHANDLE) && GpiDestroyPS(on));
    return DevCloseDC(hdc);
}

/* What a space that records one refuses. */
static void recording(void)
{
    SIZEL none = { 0, 0 };
    HDC hdc = DevOpenDC(hab, OD_METAFILE, (PCSZ)"*", 0, NULL, NULLHANDLE);
    HPS on = GpiCreatePS(hab, hdc, &none, PU_PELS | GPIA_ASSOC);
    P(GpiDrawDynamics, PMERR_INV_FOR_THIS_DC_TYPE, "a space that records a metafile", !GpiDrawDynamics(on));
    P(GpiRemoveDynamics, PMERR_INV_FOR_THIS_DC_TYPE, "a space that records a metafile", !GpiRemoveDynamics(on, 1, 2));
    needs("the space to go", GpiAssociate(on, NULLHANDLE) && GpiDestroyPS(on));
    GpiDeleteMetaFile(DevCloseDC(hdc));
}

/* A file that is no metafile. */
static void stray_file(void)
{
    HFILE file;
    ULONG done;
    needs("a file", DosOpen((PCSZ)"ERRORS.MET", &file, &done, 0, FILE_NORMAL, OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_REPLACE_IF_EXISTS,
                            OPEN_ACCESS_WRITEONLY | OPEN_SHARE_DENYREADWRITE, NULL) == NO_ERROR
                    && DosWrite(file, "junk", 4, &done) == NO_ERROR && DosClose(file) == NO_ERROR);
    P(GpiLoadMetaFile, PMERR_INV_METAFILE, "the file is no metafile", GpiLoadMetaFile(hab, (PCSZ)"ERRORS.MET") == GPI_ERROR);
    DosDelete((PCSZ)"ERRORS.MET");
}

void gpi_metafiles(void)
{
    static BYTE bits[64];
    LONG segments = 0, wrong[PMF_DEFAULTS + 1] = { 0 };
    CHAR text[16];
    HMF hmf = a_metafile(), copy;
    needs("a metafile", hmf != NULLHANDLE && hmf != (HMF)DEV_ERROR);
    wrong[PMF_SUPPRESS] = 99;

    P(GpiPlayMetaFile, PMERR_INV_HMF, "no such metafile", GpiPlayMetaFile(hps, BAD_HMF, 0, NULL, &segments, 0, NULL) == GPI_ERROR);
    P(GpiPlayMetaFile, PMERR_INV_LENGTH_OR_COUNT, "a negative number of options, or a negative length", GpiPlayMetaFile(hps, hmf, -1, NULL, &segments, 0, NULL) == GPI_ERROR);
    P(GpiPlayMetaFile, PMERR_INV_PLAY_METAFILE_OPTION, "an option PM does not define", GpiPlayMetaFile(hps, hmf, PMF_DEFAULTS + 1, wrong, &segments, sizeof text, (PSZ)text) == GPI_ERROR);
    GpiSetDrawingMode(hps, DM_RETAIN);
    needs("a segment", GpiOpenSegment(hps, 1));
    P(GpiPlayMetaFile, PMERR_INV_IN_SEG, "a segment is open", GpiPlayMetaFile(hps, hmf, 0, NULL, &segments, 0, NULL) == GPI_ERROR);
    GpiCloseSegment(hps);
    GpiResetPS(hps, GRES_ALL);

    P(GpiCopyMetaFile, PMERR_INV_HMF, "no such metafile", GpiCopyMetaFile(BAD_HMF) == GPI_ERROR);
    P(GpiDeleteMetaFile, PMERR_INV_HMF, "no such metafile", !GpiDeleteMetaFile(BAD_HMF));
    P(GpiQueryMetaFileLength, PMERR_INV_HMF, "no such metafile", GpiQueryMetaFileLength(BAD_HMF) == GPI_ALTERROR);
    P(GpiQueryMetaFileBits, PMERR_INV_HMF, "no such metafile", !GpiQueryMetaFileBits(BAD_HMF, 0, 8, bits));
    P(GpiQueryMetaFileBits, PMERR_INV_METAFILE_LENGTH, "a negative length, or more than there are", !GpiQueryMetaFileBits(hmf, 0, -1, bits));
    P(GpiQueryMetaFileBits, PMERR_INV_METAFILE_OFFSET, "a negative place, or one past the end", !GpiQueryMetaFileBits(hmf, -1, 8, bits));
    P(GpiQueryMetaFileBits, PMERR_INV_METAFILE_LENGTH, "no memory for them", !GpiQueryMetaFileBits(hmf, 0, 8, NOWHERE));
    P(GpiSetMetaFileBits, PMERR_INV_HMF, "no such metafile", !GpiSetMetaFileBits(BAD_HMF, 0, 8, bits));
    P(GpiSetMetaFileBits, PMERR_INV_METAFILE_LENGTH, "a negative length", !GpiSetMetaFileBits(hmf, 0, -1, bits));
    P(GpiSetMetaFileBits, PMERR_INV_METAFILE_OFFSET, "a negative place, or one past the end", !GpiSetMetaFileBits(hmf, -1, 8, bits));
    P(GpiSetMetaFileBits, PMERR_INV_METAFILE_LENGTH, "no memory at them", !GpiSetMetaFileBits(hmf, 0, 8, NOWHERE));
    copy = GpiCopyMetaFile(hmf);
    needs("a copy that is no metafile any more", copy != GPI_ERROR && GpiSetMetaFileBits(copy, 0, sizeof bits, bits));
    P(GpiPlayMetaFile, PMERR_INV_METAFILE, "its bits are no metafile's any more", GpiPlayMetaFile(hps, copy, 0, NULL, &segments, 0, NULL) == GPI_ERROR);
    P(GpiSaveMetaFile, PMERR_INV_HMF, "no such metafile", !GpiSaveMetaFile(BAD_HMF, (PCSZ)"ERRORS.MET"));
    P(GpiSaveMetaFile, PMERR_INV_METAFILE, "its bits are no metafile's any more", !GpiSaveMetaFile(copy, (PCSZ)"ERRORS.MET"));
    P(GpiSaveMetaFile, PMERR_DOSOPEN_FAILURE, "the file is there already, or cannot be made", !GpiSaveMetaFile(hmf, (PCSZ)"NOSUCH\\ERRORS.MET"));
    P(GpiLoadMetaFile, PMERR_DOSOPEN_FAILURE, "the file cannot be opened", GpiLoadMetaFile(hab, (PCSZ)"NOSUCH.MET") == GPI_ERROR);
    stray_file();
    recording();
    needs("no metafile left", GpiDeleteMetaFile(copy) && GpiDeleteMetaFile(hmf));
}
