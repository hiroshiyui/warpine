/* SPDX-License-Identifier: GPL-3.0-or-later */
/* session.h - session restore for WPSHELL /DESKTOP (ADR-0199, session.c). */
#ifndef WPSHELL_SESSION_H
#define WPSHELL_SESSION_H

/* The last session's programs started again, as the Restore setting says
 * (a message box owned by `owner` for "ask"); the records are taken and
 * deleted either way. The result describes what was done. */
const char *session_restore( HWND owner );

/* A package's program recorded for the next session (RecordSession,
 * ADR-0199 addendum) while Shut down marks the user profile: `program` its
 * .WAP in C:\WARPINE\APPS or a path through it, its parameters, `pos` a
 * record's POS ("x,y,cx,cy,state"), checked as a record read back is; 1
 * when it is recorded (or was already). */
int session_record( const char *program, const char *params, const char *pos );

/* WPSHELL /RESTORE ALWAYS|ASK|NEVER: the setting written; the exit code. */
int session_set_restore( const char *how );

#endif
