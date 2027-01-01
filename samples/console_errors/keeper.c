/* SPDX-License-Identifier: GPL-3.0-or-later */
/* keeper.c - waiting to save and to redraw the screen, pop-ups and the
 * screen's lock. */
#include "console_errors.h"

static volatile ULONG save_answer, mode_answer;
static volatile BOOL let_go;

static VOID APIENTRY waits_to_save(ULONG_PTR unused)
{
    USHORT what;
    (void)unused;
    save_answer = VioSavRedrawWait(VSRWI_SAVEANDREDRAW, &what, 0);
}

static VOID APIENTRY waits_for_the_mode(ULONG_PTR unused)
{
    USHORT what;
    (void)unused;
    mode_answer = VioModeWait(VMWR_POPUP, &what, 0);
}

static VOID APIENTRY locks(ULONG_PTR unused)
{
    UCHAR not_locked;
    (void)unused;
    VioScrLock(0, &not_locked, 0);
    while (!let_go) DosSleep(20);
}

void keeper(void)
{
    USHORT what, options = 0;
    UCHAR not_locked;
    VIOCURSORINFO cursor;

    BAD_PARMS(VioSavRedrawWait, "request 2", 2, &what, 0);
    BAD_VIO(VioSavRedrawWait, 0, &what);
    BAD_PARMS(VioSavRedrawUndo, "indicator 2", 2, 0, 0);
    BAD_VIO(VioSavRedrawUndo, 0, 0);
    E(VioSavRedrawUndo, ERROR_VIO_NO_SAVE_RESTORE_THD, "no thread waits", VioSavRedrawUndo(UNDOI_RELEASEOWNER, 0, 0));
    BAD_PARMS(VioModeWait, "request 1", 1, &what, 0);
    BAD_PARMS(VioModeUndo, "indicator 2", 2, 0, 0);
    E(VioModeUndo, ERROR_VIO_BAD_RESERVE, "the reserved word", VioModeUndo(0, 0, 1));
    E(VioModeUndo, ERROR_VIO_NO_MODE_THREAD, "no thread waits", VioModeUndo(UNDOI_RELEASEOWNER, 0, 0));

    start(waits_to_save);
    E(VioSavRedrawWait, ERROR_VIO_FUNCTION_OWNED, "another thread waits", VioSavRedrawWait(0, &what, 0));
    options = 2;
    E(VioPopUp, ERROR_VIO_TRANSPARENT_POPUP, "a transparent one while a thread waits to save", VioPopUp(&options, 0));
    needs("VioSavRedrawUndo", VioSavRedrawUndo(UNDOI_RELEASEOWNER, UNDOK_ERRORCODE, 0));
    DosSleep(300);
    E(VioSavRedrawWait, ERROR_VIO_RETURN, "VioSavRedrawUndo", save_answer);
    start(waits_for_the_mode);
    E(VioModeWait, ERROR_VIO_FUNCTION_OWNED, "another thread waits", VioModeWait(0, &what, 0));
    needs("VioModeUndo", VioModeUndo(UNDOI_RELEASEOWNER, UNDOK_ERRORCODE, 0));
    DosSleep(300);
    E(VioModeWait, ERROR_VIO_RETURN, "VioModeUndo", mode_answer);

    options = 4;
    BAD_PARMS(VioPopUp, "a reserved bit", &options, 0);
    options = 0;
    BAD_VIO(VioPopUp, &options);
    E(VioEndPopUp, ERROR_VIO_INVALID_HANDLE, "no such handle", VioEndPopUp(NO_SPACE));
    E(VioEndPopUp, ERROR_VIO_NO_POPUP, "none is open", VioEndPopUp(0));
    needs("VioPopUp", VioPopUp(&options, 0));
    E(VioPopUp, ERROR_VIO_EXISTING_POPUP, "one is open", VioPopUp(&options, 0));
    E(VioPrtSc, ERROR_VIO_ILLEGAL_DURING_POPUP, "a pop-up is open", VioPrtSc(0));
    needs("a call a pop-up allows", VioGetCurType(&cursor, 0));
    needs("VioEndPopUp", VioEndPopUp(0));

    E(VioScrLock, ERROR_VIO_WAIT_FLAG, "a wait flag of 2", VioScrLock(2, &not_locked, 0));
    BAD_VIO(VioScrLock, 0, &not_locked);
    BAD_PARMS(VioScrLock, "no memory for the answer", 0, NULL, 0);
    E(VioScrUnLock, ERROR_VIO_INVALID_HANDLE, "no such handle", VioScrUnLock(NO_SPACE));
    E(VioScrUnLock, ERROR_VIO_UNLOCK, "it is not locked", VioScrUnLock(0));
    start(locks);
    E(VioScrLock, ERROR_VIO_LOCK, "another thread's lock", VioScrLock(1, &not_locked, 0));
    needs("VioScrUnLock", VioScrUnLock(0));
    let_go = TRUE;
}
