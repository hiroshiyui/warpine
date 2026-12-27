/* SPDX-License-Identifier: GPL-3.0-or-later
 * wrpime.h - input method engines in C (ADR-0215), Warpine's own.
 *
 * An engine is a WE DLL without windows that Warpine asks about each key
 * typed into a text field; Warpine draws the composition and the
 * candidates. It exports WrpImeEngine, which fills in a WRPIMEENGINE and
 * hands it to WrpImeServe:
 *
 *   static VOID key(PVOID pv, const WRPIMEKEY *pKey, PWRPIMEANSWER pAnswer) { ... }
 *   static const WRPIMEENGINE engine = { focus, key, choose };
 *   APIRET WrpImeEngine(VOID) { return WrpImeServe(&engine, NULL); }
 *
 * Link it with `lx-link --we --dll --export WrpImeEngine` and $(OS2_WE_DLL0).
 * Warpine loads the DLL into a process of its own, which runs nothing else
 * and ends with WrpImeEngine; no program loads it.
 *
 * Texts are UTF-8 whatever the process codepage is, and lengths in them are
 * counted in characters (code points). An engine's standard input and output
 * are its link to Warpine: it reads and prints nothing there itself. Try one
 * with `warpine --try-engine ENGINE.DLL`; a user installs it as a package
 * whose manifest has [input-engine]. These are the C library's functions,
 * not calls of a DLL; crates/warpine-os2's `ime` is the same in Rust. */
#ifndef WRPIME_H
#define WRPIME_H

#include <os2.h>

#ifdef __cplusplus
extern "C" {
#endif

/* What an answer may hold; Warpine gives up an engine that says more. */
#define WRPIME_MAX_COMMIT      1024  /* characters */
#define WRPIME_MAX_COMPOSITION 256   /* characters */
#define WRPIME_MAX_SEGMENTS    64
#define WRPIME_MAX_CANDIDATES  256
#define WRPIME_MAX_CANDIDATE   32    /* characters */
#define WRPIME_MAX_MODE        8     /* characters */
#define WRPIME_MAX_KEYS        10    /* characters, and candidates to a page */
#define WRPIME_MAX_LABELS      512   /* characters */

/* A key, as WM_CHAR tells it, with its character in Unicode. */
typedef struct _WRPIMEKEY {
    USHORT fsFlags;   /* KC_SHIFT, KC_CTRL, KC_ALT, KC_KEYUP */
    USHORT usVk;      /* VK_*, 0 for none */
    UCHAR  ucScan;
    ULONG  ulChar;    /* what the key types in the keyboard's layout, 0 for nothing */
} WRPIMEKEY, *PWRPIMEKEY;

/* How a part of the composition is shown. */
#define WRPIME_RAW       0   /* as typed */
#define WRPIME_CONVERTED 1
#define WRPIME_SELECTED  2   /* the one being converted */

typedef struct _WRPIMESEGMENT {
    USHORT cch;       /* its length, in characters */
    USHORT usKind;    /* WRPIME_RAW ... */
} WRPIMESEGMENT, *PWRPIMESEGMENT;

/* The whole state after a request: what is left out is not there any more.
 * It is all zero when an engine gets it, which says "not taken, nothing
 * composed"; a NULL text is an empty one. What it points to stays the
 * engine's, unchanged until the next request. */
typedef struct _WRPIMEANSWER {
    BOOL                 fTaken;          /* the key was the engine's: the program does not get it */
    const char          *pszCommit;       /* text for the program, which gets it before a key not taken */
    const char          *pszComposition;  /* the text being composed */
    ULONG                ulCursor;        /* the cursor in it, in characters from its start */
    const WRPIMESEGMENT *paSegments;      /* its parts: all of it, or none */
    ULONG                cSegments;
    const char *const   *papszCandidates;
    ULONG                cCandidates;
    ULONG                ulSelected;      /* the chosen candidate; 0 without any */
    const char          *pszMode;         /* what the mode indicator shows */
    const char          *pszKeys;         /* the keys that take a page's candidates, which label them; as many
                                           * to a page. NULL or "" for 123456789 */
} WRPIMEANSWER, *PWRPIMEANSWER;

/* An engine's three functions. Each answers within a second: a later answer
 * is not waited for, and the engine is started afresh. pv is what the engine
 * gave WrpImeServe. */
typedef struct _WRPIMEENGINE {
    /* The focus is in a new text field (fText), or in none: what was being
     * composed is over, and a commit in the answer goes nowhere. */
    VOID (*pfnFocus)(PVOID pv, BOOL fText, PWRPIMEANSWER pAnswer);
    /* A key was pressed or let go in a text field. */
    VOID (*pfnKey)(PVOID pv, const WRPIMEKEY *pKey, PWRPIMEANSWER pAnswer);
    /* The user pointed at candidate ulIndex of the last answer. */
    VOID (*pfnChoose)(PVOID pv, ULONG ulIndex, PWRPIMEANSWER pAnswer);
    /* What the keys of the keyboard on the screen are labelled with, beside
     * their letters: words apart by spaces, each a key's character and its
     * label ("1\u3105 q\u3106"). NULL: nothing. */
    PCSZ pszLabels;
} WRPIMEENGINE, *PWRPIMEENGINE;

/* What an engine's DLL exports; its result is the process's. */
APIRET WrpImeEngine(VOID);

/* Answer Warpine's requests until they end: NO_ERROR then; DosRead's or
 * DosWrite's error; ERROR_BAD_FORMAT for a request this version does not
 * know; ERROR_INVALID_DATA for an answer that breaks a rule, which is not
 * sent (WrpImeCheck names the rule). */
APIRET WrpImeServe(const WRPIMEENGINE *pEngine, PVOID pv);

/* WrpImeServe over another stream, to test an engine without Warpine. Both
 * functions do as DosRead and DosWrite on one handle: *pcb of the cb bytes
 * were read or written, 0 at the end. */
typedef APIRET (*PFNWRPIMEREAD)(PVOID pBuffer, ULONG cb, PULONG pcb);
typedef APIRET (*PFNWRPIMEWRITE)(const VOID *pBuffer, ULONG cb, PULONG pcb);
APIRET WrpImeServeOver(const WRPIMEENGINE *pEngine, PVOID pv, PFNWRPIMEREAD pfnRead, PFNWRPIMEWRITE pfnWrite);

/* The rule *pAnswer breaks, in words, or NULL. */
PCSZ WrpImeCheck(const WRPIMEANSWER *pAnswer);

#ifdef __cplusplus
}
#endif

#endif
