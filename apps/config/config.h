/* SPDX-License-Identifier: GPL-3.0-or-later
 * apps/config/config.h - System Setup's resource IDs (ADR-0204). */
#ifndef CONFIG_H
#define CONFIG_H

#define ID_CONFIG          1

/* The pages, dialog templates shown in the notebook. */
#define ID_PAGE_DRIVES     100
#define ID_PAGE_LOCALE     200
#define ID_PAGE_COLORS     300
#define ID_PAGE_SCREEN     400
#define ID_PAGE_PACKAGES   500
#define ID_PAGE_KEYBOARD   600
#define ID_PAGE_POINTER    700
#define ID_PAGE_INPUT      800

#define IDD_DRIVE_LIST     101
#define IDD_DRIVE_NOTE     102

#define IDD_REGION         201
#define IDD_CODEPAGE       202
#define IDD_LOCALE_SAVE    203
#define IDD_LOCALE_STATUS  204
#define IDD_LANGUAGE       205
#define IDD_LOCALE_PREVIEW 206
#define IDD_ASPECTS        207
/* The second and the third language. */
#define IDD_LANGUAGE_NEXT  208
#define NEXT_LANGUAGES     2
/* The dialog of the single aspects, a list each from IDD_ASPECT_FIRST. */
#define ID_ASPECTS         230
#define IDD_ASPECT_FIRST   231
#define ASPECTS            5

/* One entry field per colour, IDD_COLOR_FIRST + its row; its label at
 * IDD_COLOR_LABEL + the row. */
#define IDD_COLOR_FIRST    301
#define IDD_COLOR_LABEL    321
#define IDD_COLOR_ROWS     6
#define IDD_COLOR_APPLY    341
#define IDD_COLOR_SAVE     342
#define IDD_COLOR_RESET    343
#define IDD_COLOR_STATUS   344

#define IDD_SCREEN_SIZE    401
#define IDD_SCREEN_NOTE    402
#define IDD_SOUND_NOTE     403

#define IDD_PACKAGE_LIST   501
#define IDD_PACKAGE_PERMS  502

#define IDD_KEYBOARD        601
#define IDD_KEYBOARD_LIST   602
#define IDD_KEYBOARD_SAVE   603
#define IDD_KEYBOARD_STATUS 604
#define IDD_KEYBOARD_LABEL  605

#define IDD_POINTER_DBLCLK  701
#define IDD_POINTER_SWAP    702
#define IDD_POINTER_SAVE    703
#define IDD_POINTER_STATUS  704
#define IDD_POINTER_LABEL   705

#define IDD_INPUT_USED      801
#define IDD_INPUT_OTHERS    802
#define IDD_INPUT_ADD       803
#define IDD_INPUT_REMOVE    804
#define IDD_INPUT_UP        805
#define IDD_INPUT_DOWN      806
/* One button per way to go to the next, in their table's order. */
#define IDD_INPUT_NEXT      811
#define IDD_INPUT_NEXTS     3
#define IDD_INPUT_SAVE      821
#define IDD_INPUT_BAR       831 /* and the two after it */
#define IDD_INPUT_BARS      3
#define IDD_INPUT_CLEAR     822
#define IDD_INPUT_ABOUT     823
#define IDD_INPUT_STATUS    824

#endif
