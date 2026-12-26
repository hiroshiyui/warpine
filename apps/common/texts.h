/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * texts.h - the texts an application shows from its C code, in the user's
 * languages (ADR-0237).
 *
 * The application's texts.def lists them, a line each:
 *
 *     APP_TEXT( 1, UNTITLED, "Untitled" )
 *
 * and T( UNTITLED ) is that text. The application's resource script takes
 * the same lines into a string table:
 *
 *     #include "../common/texts.h"
 *     STRINGTABLE
 *     BEGIN
 *     #define APP_TEXT( n, name, english ) TEXTS_BASE + n, english
 *     #include "texts.def"
 *     END
 *
 * which os2rc --po compiles again for each language. What is not shown to
 * the user (printf, names of files, keys and classes) stays a string in
 * the code.
 */
#ifndef APPS_COMMON_TEXTS_H
#define APPS_COMMON_TEXTS_H

/* The first text's string number less one. */
#define TEXTS_BASE 1000

#ifndef RC_INVOKED

/* The longest text a string resource holds, in bytes. */
#define TEXT_MAX 255

enum {
#define APP_TEXT( n, name, english ) T_##name = n,
#include "texts.def"
#undef APP_TEXT
    T_END
};

static const char *const app_english[] = {
#define APP_TEXT( n, name, english ) [n] = english,
#include "texts.def"
#undef APP_TEXT
};

/* Text `n` for the user: the string resource, which Warpine gives in their
 * language, loaded once; the English one where there is no memory. */
static const char *app_text( int n )
{
    static const char *kept[sizeof( app_english ) / sizeof( app_english[0] )];
    char  buf[TEXT_MAX + 1];
    char *copy;
    LONG  len;
    if( kept[n] ) return( kept[n] );
    len = WinLoadString( 0, NULLHANDLE, TEXTS_BASE + n, sizeof( buf ), buf );
    if( len <= 0 || !( copy = malloc( len + 1 ) ) ) return( app_english[n] );
    memcpy( copy, buf, len );
    copy[len] = '\0';
    kept[n] = copy;
    return( copy );
}

#define T( name ) app_text( T_##name )

#endif
#endif
