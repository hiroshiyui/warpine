/* SPDX-License-Identifier: GPL-3.0-or-later */
/* spaces.c - presentation spaces. */
#include "console_errors.h"

void spaces(void)
{
    HVPS space;
    SHORT a, b;

    BAD_PARMS(VioCreatePS, "no rows", &space, 0, 20, 0, 1, 0);
    needs("VioCreatePS", VioCreatePS(&space, 10, 20, 0, 1, 0));
    E(VioDestroyPS, ERROR_VIO_INVALID_HANDLE, "no such space", VioDestroyPS(NO_SPACE));
    BAD_VIO(VioAssociate, NULLHANDLE);
    BAD_PARMS(VioAssociate, "no device context", (LHANDLE)0x7777, space);
    BAD_VIO(VioSetDeviceCellSize, 16, 8);
    BAD_PARMS(VioSetDeviceCellSize, "a height of 0", 0, 8, space);
    BAD_VIO(VioGetDeviceCellSize, &a, &b);
    BAD_PARMS(VioGetDeviceCellSize, "no memory", NULL, &b, space);
    BAD_VIO(VioGetOrg, &a, &b);
    BAD_PARMS(VioGetOrg, "no memory", NULL, &b, space);
    BAD_VIO(VioSetOrg, 0, 0);
    E(VioSetOrg, ERROR_VIO_ROW, "a row below the space", VioSetOrg(10, 0, space));
    E(VioSetOrg, ERROR_VIO_COL, "a column beyond it", VioSetOrg(0, 20, space));
    BAD_VIO(VioShowPS, 1, 1, 0);
    BAD_PARMS(VioShowPS, "a cell beyond the space", 1, 1, 200, space);
    needs("VioDestroyPS", VioDestroyPS(space));
}
