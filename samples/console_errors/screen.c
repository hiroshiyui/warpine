/* SPDX-License-Identifier: GPL-3.0-or-later */
/* screen.c - the calls on the screen. */
#include <string.h>
#include "console_errors.h"

#define ROW_ERROR    "a row below the screen"
#define COLUMN_ERROR "a column beyond it"
#define NO_MEMORY    "no memory there"

static void cells(void)
{
    CHAR text[4] = "x";
    BYTE cell[2] = { 'x', 7 };
    USHORT n = 2, type, row, column;

    E(VioWrtCellStr, ERROR_VIO_ROW, ROW_ERROR, VioWrtCellStr(text, 2, FAR, 0, 0));
    E(VioWrtCellStr, ERROR_VIO_COL, COLUMN_ERROR, VioWrtCellStr(text, 2, 0, FAR, 0));
    BAD_PARMS(VioWrtCellStr, NO_MEMORY, NULL, 2, 0, 0, 0);
    BAD_VIO(VioWrtCellStr, text, 2, 0, 0);
    E(VioWrtCharStr, ERROR_VIO_ROW, ROW_ERROR, VioWrtCharStr(text, 1, FAR, 0, 0));
    E(VioWrtCharStr, ERROR_VIO_COL, COLUMN_ERROR, VioWrtCharStr(text, 1, 0, FAR, 0));
    BAD_PARMS(VioWrtCharStr, NO_MEMORY, NULL, 1, 0, 0, 0);
    BAD_VIO(VioWrtCharStr, text, 1, 0, 0);
    E(VioWrtCharStrAtt, ERROR_VIO_ROW, ROW_ERROR, VioWrtCharStrAtt(text, 1, FAR, 0, cell, 0));
    E(VioWrtCharStrAtt, ERROR_VIO_COL, COLUMN_ERROR, VioWrtCharStrAtt(text, 1, 0, FAR, cell, 0));
    BAD_PARMS(VioWrtCharStrAtt, "no memory at the attribute", text, 1, 0, 0, NULL, 0);
    BAD_VIO(VioWrtCharStrAtt, text, 1, 0, 0, cell);
    E(VioWrtNAttr, ERROR_VIO_ROW, ROW_ERROR, VioWrtNAttr(cell, 1, FAR, 0, 0));
    E(VioWrtNAttr, ERROR_VIO_COL, COLUMN_ERROR, VioWrtNAttr(cell, 1, 0, FAR, 0));
    BAD_PARMS(VioWrtNAttr, NO_MEMORY, NULL, 1, 0, 0, 0);
    BAD_VIO(VioWrtNAttr, cell, 1, 0, 0);
    E(VioWrtNCell, ERROR_VIO_ROW, ROW_ERROR, VioWrtNCell(cell, 1, FAR, 0, 0));
    E(VioWrtNCell, ERROR_VIO_COL, COLUMN_ERROR, VioWrtNCell(cell, 1, 0, FAR, 0));
    BAD_PARMS(VioWrtNCell, NO_MEMORY, NULL, 1, 0, 0, 0);
    BAD_VIO(VioWrtNCell, cell, 1, 0, 0);
    E(VioWrtNChar, ERROR_VIO_ROW, ROW_ERROR, VioWrtNChar(text, 1, FAR, 0, 0));
    E(VioWrtNChar, ERROR_VIO_COL, COLUMN_ERROR, VioWrtNChar(text, 1, 0, FAR, 0));
    BAD_PARMS(VioWrtNChar, NO_MEMORY, NULL, 1, 0, 0, 0);
    BAD_VIO(VioWrtNChar, text, 1, 0, 0);
    E(VioReadCellStr, ERROR_VIO_ROW, ROW_ERROR, VioReadCellStr(text, &n, FAR, 0, 0));
    E(VioReadCellStr, ERROR_VIO_COL, COLUMN_ERROR, VioReadCellStr(text, &n, 0, FAR, 0));
    BAD_PARMS(VioReadCellStr, "no memory for the length", text, NULL, 0, 0, 0);
    BAD_VIO(VioReadCellStr, text, &n, 0, 0);
    E(VioReadCharStr, ERROR_VIO_ROW, ROW_ERROR, VioReadCharStr(text, &n, FAR, 0, 0));
    E(VioReadCharStr, ERROR_VIO_COL, COLUMN_ERROR, VioReadCharStr(text, &n, 0, FAR, 0));
    BAD_PARMS(VioReadCharStr, "no memory for the length", text, NULL, 0, 0, 0);
    BAD_VIO(VioReadCharStr, text, &n, 0, 0);
    E(VioCheckCharType, ERROR_VIO_ROW, ROW_ERROR, VioCheckCharType(&type, FAR, 0, 0));
    E(VioCheckCharType, ERROR_VIO_COL, COLUMN_ERROR, VioCheckCharType(&type, 0, FAR, 0));
    BAD_PARMS(VioCheckCharType, NO_MEMORY, NULL, 0, 0, 0);
    BAD_VIO(VioCheckCharType, &type, 0, 0);

    BAD_PARMS(VioScrollUp, "no cell to fill with", 0, 0, 1, 1, 1, NULL, 0);
    BAD_VIO(VioScrollUp, 0, 0, 1, 1, 1, cell);
    BAD_PARMS(VioScrollDn, "no cell to fill with", 0, 0, 1, 1, 1, NULL, 0);
    BAD_VIO(VioScrollDn, 0, 0, 1, 1, 1, cell);
    BAD_PARMS(VioScrollLf, "no cell to fill with", 0, 0, 1, 1, 1, NULL, 0);
    BAD_VIO(VioScrollLf, 0, 0, 1, 1, 1, cell);
    BAD_PARMS(VioScrollRt, "no cell to fill with", 0, 0, 1, 1, 1, NULL, 0);
    BAD_VIO(VioScrollRt, 0, 0, 1, 1, 1, cell);
    BAD_PARMS(VioWrtTTY, NO_MEMORY, NULL, 1, 0);
    BAD_VIO(VioWrtTTY, text, 1);

    E(VioSetCurPos, ERROR_VIO_ROW, ROW_ERROR, VioSetCurPos(FAR, 0, 0));
    E(VioSetCurPos, ERROR_VIO_COL, COLUMN_ERROR, VioSetCurPos(0, FAR, 0));
    BAD_VIO(VioSetCurPos, 0, 0);
    BAD_PARMS(VioGetCurPos, NO_MEMORY, &row, NULL, 0);
    BAD_VIO(VioGetCurPos, &row, &column);
}

static void cursor_and_modes(void)
{
    VIOCURSORINFO cursor = { 14, 15, 2, 0 };
    VIOMODEINFO mode;
    VIOCONFIGINFO config;
    USHORT ansi;

    BAD_PARMS(VioGetCurType, NO_MEMORY, NULL, 0);
    BAD_VIO(VioGetCurType, &cursor);
    E(VioSetCurType, ERROR_VIO_WIDTH, "a width of 2", VioSetCurType(&cursor, 0));
    cursor.cx = 1;
    cursor.cEnd = 99;
    BAD_PARMS(VioSetCurType, "scan line 99", &cursor, 0);
    BAD_VIO(VioSetCurType, &cursor);
    BAD_PARMS(VioGetAnsi, NO_MEMORY, NULL, 0);
    BAD_VIO(VioGetAnsi, &ansi);
    BAD_PARMS(VioSetAnsi, "neither on nor off", 2, 0);
    BAD_VIO(VioSetAnsi, ANSI_ON);

    memset(&mode, 0, sizeof mode);
    mode.cb = sizeof mode;
    BAD_PARMS(VioGetMode, "no record", NULL, 0);
    BAD_VIO(VioGetMode, &mode);
    needs("VioGetMode", VioGetMode(&mode, 0));
    BAD_PARMS(VioSetMode, "no record", NULL, 0);
    BAD_VIO(VioSetMode, &mode);
    mode.fbType |= VGMT_GRAPHICS;
    E(VioSetMode, ERROR_VIO_MODE, "a graphics mode", VioSetMode(&mode, 0));
    mode.fbType = 0x80;
    BAD_PARMS(VioSetMode, "a reserved bit", &mode, 0);
    mode.cb = 2;
    E(VioSetMode, ERROR_VIO_INVALID_LENGTH, "a record of 2 bytes", VioSetMode(&mode, 0));
    mode.cb = 1;
    E(VioGetMode, ERROR_VIO_INVALID_LENGTH, "a record of 1 byte", VioGetMode(&mode, 0));

    memset(&config, 0, sizeof config);
    config.cb = sizeof config;
    BAD_PARMS(VioGetConfig, "configuration 5", 5, &config, 0);
    BAD_VIO(VioGetConfig, 0, &config);
    config.cb = 1;
    E(VioGetConfig, ERROR_VIO_INVALID_LENGTH, "a record of 1 byte", VioGetConfig(0, &config, 0));
}

static void state_and_fonts(void)
{
    VIOINTENSITY state = { 6, 9, 0 };
    VIOFONTINFO font;
    USHORT cp, length;
    ULONG buffer;
    VIOPHYSBUF physical;

    BAD_PARMS(VioGetState, "no such request", &state, 0);
    BAD_PARMS(VioSetState, "no such request", &state, 0);
    state.type = 2;
    BAD_VIO(VioGetState, &state);
    BAD_VIO(VioSetState, &state);
    state.cb = 5;
    E(VioGetState, ERROR_VIO_INVALID_LENGTH, "a record of 5 bytes", VioGetState(&state, 0));
    E(VioSetState, ERROR_VIO_INVALID_LENGTH, "a record of 5 bytes", VioSetState(&state, 0));

    BAD_PARMS(VioGetCp, "the reserved word", 1, &cp, 0);
    BAD_VIO(VioGetCp, 0, &cp);
    E(VioSetCp, ERROR_VIO_BAD_CP, "code page 1", VioSetCp(0, 1, 0));
    BAD_PARMS(VioSetCp, "the reserved word", 1, 437, 0);
    BAD_VIO(VioSetCp, 0, 437);

    memset(&font, 0, sizeof font);
    font.cb = sizeof font;
    font.type = VGFI_GETROMFONT;
    font.cxCell = 9;
    font.cyCell = 99;
    E(VioGetFont, ERROR_VIO_FONT, "a font of 9 by 99 pels", VioGetFont(&font, 0));
    BAD_VIO(VioGetFont, &font);
    BAD_PARMS(VioGetFont, "no record", NULL, 0);
    E(VioSetFont, ERROR_VIO_FONT, "a font of 9 by 99 pels", VioSetFont(&font, 0));
    BAD_VIO(VioSetFont, &font);
    BAD_PARMS(VioSetFont, "no record", NULL, 0);
    font.cb = 10;
    E(VioGetFont, ERROR_VIO_INVALID_LENGTH, "a record of 10 bytes", VioGetFont(&font, 0));
    E(VioSetFont, ERROR_VIO_INVALID_LENGTH, "a record of 10 bytes", VioSetFont(&font, 0));

    BAD_PARMS(VioGetBuf, NO_MEMORY, NULL, &length, 0);
    BAD_VIO(VioGetBuf, &buffer, &length);
    /* Ignored in a program that has not asked for the buffer. */
    needs("VioGetBuf", VioGetBuf(&buffer, &length, 0));
    BAD_PARMS(VioShowBuf, "cells beyond the buffer", 65000, 500, 0);
    BAD_VIO(VioShowBuf, 0, 2);
    memset(&physical, 0, sizeof physical);
    E(VioGetPhysBuf, ERROR_VIO_EXTENDED_SG, "always", VioGetPhysBuf(&physical, 0));
    E(VioPrtSc, ERROR_VIO_SMG_ONLY, "always", VioPrtSc(0));
    E(VioPrtScToggle, ERROR_VIO_SMG_ONLY, "always", VioPrtScToggle(0));
}

void screen(void)
{
    cells();
    cursor_and_modes();
    state_and_fonts();
}
