/* SPDX-License-Identifier: GPL-3.0-or-later */
/* mouse.c - the mouse's calls. */
#include <string.h>
#include "console_errors.h"

#define BAD_MOUSE(call, ...) E(call, ERROR_MOUSE_INV_HANDLE, "no such handle", call(__VA_ARGS__, other))
#define BAD_VALUE(call, when, ...) E(call, ERROR_MOUSE_INV_PARMS, when, call(__VA_ARGS__, mine))
/* A query of one record: no handle and no memory. */
#define QUERY(call, record) do { BAD_MOUSE(call, record); BAD_VALUE(call, "no memory for the answer", NULL); } while (0)

void mouse(void)
{
    HMOU mine = 0, other;
    MOUEVENTINFO event;
    USHORT wait = 2, word = 0;
    PTRLOC place = { FAR, FAR };
    SCALEFACT scale = { 0, 0 };
    MOUQUEINFO queue;
    NOPTRRECT area = { 9, 9, 1, 1 };
    PTRSHAPE shape;
    THRESHOLD threshold;
    BYTE cells[8];

    E(MouOpen, ERROR_MOUSE_INV_MODULE, "another driver", MouOpen("NOSUCH$", &mine));
    E(MouOpen, ERROR_MOUSE_INV_PARMS, "no memory for the handle", MouOpen(NULL, NULL));
    needs("MouOpen", MouOpen(NULL, &mine));
    other = (HMOU)(mine + 7);
    needs("MouFlushQue", MouFlushQue(mine));
    BAD_MOUSE(MouReadEventQue, &event, &wait);
    E(MouReadEventQue, ERROR_MOUSE_INV_PARMS, "a wait flag of 2", MouReadEventQue(&event, &wait, mine));
    E(MouFlushQue, ERROR_MOUSE_INV_HANDLE, "no such handle", MouFlushQue(other));
    E(MouDrawPtr, ERROR_MOUSE_INV_HANDLE, "no such handle", MouDrawPtr(other));
    E(MouClose, ERROR_MOUSE_INV_HANDLE, "no such handle", MouClose(other));

    QUERY(MouGetPtrPos, &place);
    QUERY(MouGetNumMickeys, &word);
    QUERY(MouGetNumButtons, &word);
    QUERY(MouGetNumQueEl, &queue);
    QUERY(MouGetEventMask, &word);
    QUERY(MouGetScaleFact, &scale);
    QUERY(MouGetDevStatus, &word);
    QUERY(MouGetHotKey, &word);

    BAD_MOUSE(MouSetPtrPos, &place);
    BAD_VALUE(MouSetPtrPos, "a place beyond the screen", &place);
    scale.rowScale = scale.colScale = 0;
    BAD_MOUSE(MouSetScaleFact, &scale);
    BAD_VALUE(MouSetScaleFact, "a factor of 0", &scale);
    word = 0x8000;
    BAD_MOUSE(MouSetEventMask, &word);
    E(MouSetEventMask, ERROR_MOUSE_INV_MASK, "a reserved bit", MouSetEventMask(&word, mine));
    BAD_VALUE(MouSetEventMask, "no memory at the mask", NULL);
    BAD_MOUSE(MouSetDevStatus, &word);
    BAD_VALUE(MouSetDevStatus, "no memory at the status", NULL);
    BAD_MOUSE(MouSetHotKey, &word);
    BAD_VALUE(MouSetHotKey, "another button", &word);
    BAD_MOUSE(MouRemovePtr, &area);
    BAD_VALUE(MouRemovePtr, "no memory at the area", NULL);
    memset(&shape, 0, sizeof shape);
    BAD_MOUSE(MouGetPtrShape, cells, &shape);
    BAD_VALUE(MouGetPtrShape, "no record", cells, NULL);
    BAD_MOUSE(MouSetPtrShape, cells, &shape);
    BAD_VALUE(MouSetPtrShape, "no record", cells, NULL);
    memset(&threshold, 0, sizeof threshold);
    threshold.usLength = 4;
    BAD_MOUSE(MouGetThreshold, &threshold);
    BAD_VALUE(MouGetThreshold, "a record of 4 bytes", &threshold);
    BAD_MOUSE(MouSetThreshold, &threshold);
    BAD_VALUE(MouSetThreshold, "a record of 4 bytes", &threshold);

    E(MouRegister, ERROR_MOUSE_REGISTER, "always", MouRegister("A", "B", 1));
    E(MouDeRegister, ERROR_MOUSE_DEREGISTER, "always", MouDeRegister());
    E(MouInitReal, ERROR_MOUSE_SMG_ONLY, "always", MouInitReal(NULL));
    needs("MouClose", MouClose(mine));
}
