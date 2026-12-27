/* SPDX-License-Identifier: GPL-3.0-or-later */
/* textedit.h - Text Editor's resource ids (ADR-0148) */
#define ID_MAIN        1
#define ID_FIND        2
#define ID_REPLACE     3

#define IDM_FILE       100
#define IDM_NEW        101
#define IDM_OPEN       102
#define IDM_SAVE       103
#define IDM_SAVEAS     104
#define IDM_EXIT       105
#define IDM_PRINT      106
#define IDM_JOBPROPS   107
/* The recent files, inserted after Save as (at most RECENT_MAX), and the
 * separator before them. */
#define IDM_RECENT     110
#define RECENT_MAX     4
#define IDM_RECENT_SEP ( IDM_RECENT + RECENT_MAX )

#define IDM_EDIT       200
#define IDM_UNDO       201
#define IDM_CUT        202
#define IDM_COPY       203
#define IDM_PASTE      204
#define IDM_DELETE     205
#define IDM_SELECTALL  206
#define IDM_FIND       207
#define IDM_FINDNEXT   208
#define IDM_REDO       209
#define IDM_REPLACE    210

#define IDM_OPTIONS    300
#define IDM_WRAP       301
#define IDM_FONT       302
#define IDM_TOOLBAR    303
#define IDM_ENCODING   310
/* Options > Encoding: one item per entry of the editor's encodings. */
#define IDM_ENC_FIRST  311
#define IDM_ENC_PROCESS 311
#define IDM_ENC_UTF8   312
#define IDM_ENC_850    313
#define IDM_ENC_1252   314
#define IDM_ENC_LAST   314

#define IDM_HELP       400
#define IDM_ABOUT      401
#define IDM_HELPGENERAL 402
#define IDM_HELPKEYS   403
#define IDM_HELPINDEX  404

/* The help table, and the panels of textedit.ipf (ADR-0150). */
#define HELP_TABLE     500
#define HELP_SUBTABLE  501
#define PANEL_GENERAL  1
#define PANEL_KEYS     2
#define PANEL_FILES    10
#define PANEL_EDITING  11
#define PANEL_FINDING  12
#define PANEL_OPTIONS  13

/* The text's window. */
#define ID_MLE         10

/* The Find dialog. */
#define IDD_FIND_TEXT  20
#define IDD_FIND_CASE  21
#define IDD_FIND_LABEL 22

/* The Replace dialog. */
#define IDD_REPL_FIND       30
#define IDD_REPL_WITH       31
#define IDD_REPL_CASE       32
#define IDD_REPL_FIND_LABEL 33
#define IDD_REPL_WITH_LABEL 34
#define IDD_REPL_NEXT       35
#define IDD_REPL_ONE        36
#define IDD_REPL_ALL        37
