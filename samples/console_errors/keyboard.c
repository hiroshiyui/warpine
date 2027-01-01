/* SPDX-License-Identifier: GPL-3.0-or-later */
/* keyboard.c - the keyboard's calls. */
#include <string.h>
#include "console_errors.h"

void keyboard(void)
{
    static HKBD all[70000];
    KBDKEYINFO key;
    KBDINFO info;
    KBDTRANS record;
    KBDHWID id;
    STRINGINBUF length = { 8, 0 };
    CHAR line[8];
    HKBD mine;
    USHORT cp;
    ULONG rc = NO_ERROR, n;

    E(KbdOpen, ERROR_KBD_PARAMETER, "no memory for the handle", KbdOpen(NULL));
    for (n = 0; n < sizeof all / sizeof all[0] && rc == NO_ERROR; n++) rc = KbdOpen(&all[n]);
    E(KbdOpen, ERROR_KBD_NO_MORE_HANDLE, "one more than there can be", rc);
    for (n = n > 0 ? n - 1 : 0; n > 0; n--) KbdClose(all[n - 1]);
    E(KbdClose, ERROR_KBD_INVALID_HANDLE, "the default one", KbdClose(0));
    needs("KbdOpen", KbdOpen(&mine));

    E(KbdCharIn, ERROR_KBD_INVALID_IOWAIT, "a wait flag of 5", KbdCharIn(&key, 5, 0));
    BAD_KBD(KbdCharIn, &key, IO_NOWAIT);
    E(KbdCharIn, ERROR_KBD_PARAMETER, "no memory for the key", KbdCharIn(NULL, IO_NOWAIT, 0));
    E(KbdCharIn, ERROR_KBD_FOCUS_REQUIRED, "a handle the keyboard is not bound to", KbdCharIn(&key, IO_NOWAIT, mine));
    E(KbdStringIn, ERROR_KBD_INVALID_IOWAIT, "a wait flag of 5", KbdStringIn(line, &length, 5, 0));
    BAD_KBD(KbdStringIn, line, &length, IO_NOWAIT);
    E(KbdStringIn, ERROR_KBD_PARAMETER, "no memory for the lengths", KbdStringIn(line, NULL, IO_WAIT, 0));
    E(KbdStringIn, ERROR_KBD_FOCUS_REQUIRED, "a handle the keyboard is not bound to", KbdStringIn(line, &length, IO_NOWAIT, mine));
    BAD_KBD(KbdPeek, &key);
    E(KbdPeek, ERROR_KBD_PARAMETER, "no memory for the key", KbdPeek(NULL, 0));
    E(KbdPeek, ERROR_KBD_FOCUS_REQUIRED, "a handle the keyboard is not bound to", KbdPeek(&key, mine));
    E(KbdFlushBuffer, ERROR_KBD_INVALID_HANDLE, "no such handle", KbdFlushBuffer(NO_KEYBOARD));
    E(KbdFlushBuffer, ERROR_KBD_FOCUS_REQUIRED, "a handle the keyboard is not bound to", KbdFlushBuffer(mine));

    BAD_KBD(KbdGetFocus, IO_NOWAIT);
    E(KbdGetFocus, ERROR_KBD_INVALID_IOWAIT, "a wait flag of 5", KbdGetFocus(5, mine));
    E(KbdFreeFocus, ERROR_KBD_INVALID_HANDLE, "no such handle", KbdFreeFocus(NO_KEYBOARD));
    E(KbdFreeFocus, ERROR_KBD_FOCUS_REQUIRED, "the keyboard is not bound", KbdFreeFocus(mine));
    needs("KbdGetFocus", KbdGetFocus(IO_NOWAIT, mine));
    E(KbdGetFocus, ERROR_KBD_FOCUS_ALREADY_ACTIVE, "the thread bound it itself", KbdGetFocus(IO_NOWAIT, mine));
    needs("KbdFreeFocus", KbdFreeFocus(mine));
    needs("KbdClose", KbdClose(mine));

    memset(&info, 0, sizeof info);
    info.cb = sizeof info;
    BAD_KBD(KbdGetStatus, &info);
    E(KbdGetStatus, ERROR_KBD_PARAMETER, "no record", KbdGetStatus(NULL, 0));
    BAD_KBD(KbdSetStatus, &info);
    E(KbdSetStatus, ERROR_KBD_PARAMETER, "no record", KbdSetStatus(NULL, 0));
    info.fsMask = KEYBOARD_ECHO_ON | KEYBOARD_ECHO_OFF;
    E(KbdSetStatus, ERROR_KBD_INVALID_ECHO_MASK, "echo on and off", KbdSetStatus(&info, 0));
    info.fsMask = KEYBOARD_BINARY_MODE | KEYBOARD_ASCII_MODE;
    E(KbdSetStatus, ERROR_KBD_INVALID_INPUT_MASK, "both modes", KbdSetStatus(&info, 0));
    info.cb = 4;
    E(KbdGetStatus, ERROR_KBD_INVALID_LENGTH, "a record of 4 bytes", KbdGetStatus(&info, 0));
    E(KbdSetStatus, ERROR_KBD_INVALID_LENGTH, "a record of 4 bytes", KbdSetStatus(&info, 0));

    BAD_KBD(KbdGetCp, 0, &cp);
    E(KbdGetCp, ERROR_KBD_PARAMETER, "the reserved word", KbdGetCp(1, &cp, 0));
    BAD_KBD(KbdSetCp, 0, 437);
    E(KbdSetCp, ERROR_KBD_INVALID_CODEPAGE, "code page 1", KbdSetCp(0, 1, 0));
    E(KbdSetCp, ERROR_KBD_PARAMETER, "the reserved word", KbdSetCp(1, 437, 0));
    memset(&record, 0, sizeof record);
    BAD_KBD(KbdXlate, &record);
    E(KbdXlate, ERROR_KBD_PARAMETER, "no record", KbdXlate(NULL, 0));
    memset(&id, 0, sizeof id);
    id.cb = sizeof id;
    BAD_KBD(KbdGetHWID, &id);
    BAD_KBD(KbdSetHWID, &id);
    id.cb = 1;
    E(KbdGetHWID, ERROR_KBD_PARAMETER, "a record of 1 byte", KbdGetHWID(&id, 0));
    E(KbdSetHWID, ERROR_KBD_PARAMETER, "a record of 1 byte", KbdSetHWID(&id, 0));
}
