/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * memo.c - class Memo in WPSMEMO.DLL (memo.idl). The DLL exports
 * SOMInitModule, which somFindClsInFile asks SOMLoadModule to call when a
 * program asks for a stored Memo; it links WPSCLS.DLL for its parents.
 */
#include <os2.h>
#include <stdio.h>
#include "memo.ih"

SOM_Scope BOOL SOMLINK memo_wpSetup( Memo *somSelf, PSZ pszSetupString )
{
    char  text[64], title[80];
    ULONG cb = sizeof( text );
    if( !Memo_parent_WPAbstract_wpSetup( somSelf, pszSetupString ) ) return( FALSE );
    if( _wpScanSetupString( somSelf, pszSetupString, "TEXT", text, &cb ) ) {
        snprintf( title, sizeof( title ), "Memo: %s", text );
        _wpSetTitle( somSelf, title );
    }
    return( TRUE );
}

/* The module's initialization function: its class. */
void SOMLINK SOMInitModule( long major, long minor, char *className )
{
    (void)className;
    MemoNewClass( major, minor );
}
