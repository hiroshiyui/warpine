/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * main.c - wps_dll_test (ADR-0162): a Workplace class in a DLL of its own.
 * The program links WPSCLS.DLL, the SDK's Workplace classes as a DLL,
 * instead of libwps.a; WPSMEMO.DLL holds Memo, derived from WPAbstract and
 * linked with WPSCLS.DLL too. The program registers Memo
 * (WinRegisterObjectClass), creates a Memo (WinCreateObject) and asks for
 * it (wpclsQueryObject): libwps loads the class from its DLL, and Memo's
 * parent is the program's own WPAbstract.
 */
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include <wpabstract.h>

#define MEMO_ID "<WRP_MEMO_TEST>"

static int passed, total;

static void check( const char *what, int ok )
{
    total++;
    if( ok ) passed++;
    printf( "%s: %s\n", ok ? "ok" : "FAIL", what );
}

int main( void )
{
    HOBJECT   h;
    WPObject *memo;
    SOMClass *cls;
    somId     id = somIdFromString( "Memo" );

    somEnvironmentNew();
    WPAbstractNewClass( WPAbstract_MajorVersion, WPAbstract_MinorVersion );
    WinDestroyObject( WinQueryObject( MEMO_ID ) );
    WinDeregisterObjectClass( "Memo" );
    check( "WinRegisterObjectClass", WinRegisterObjectClass( "Memo", "WPSMEMO" ) );
    check( "Memo is not loaded yet", _somClassFromId( SOMClassMgrObject, id ) == NULL );
    h = WinCreateObject( "Memo", "Draft", "TEXT=buy milk;OBJECTID=" MEMO_ID, "<WP_DESKTOP>", CO_FAILIFEXISTS );
    check( "WinCreateObject", h != NULLHANDLE && WinQueryObject( MEMO_ID ) == h );
    memo = _wpclsQueryObject( _WPObject, h );
    cls = _somClassFromId( SOMClassMgrObject, id );
    check( "wpclsQueryObject: the class loaded from WPSMEMO.DLL", memo != NULL && cls != NULL && _somIsA( memo, cls ) );
    check( "Memo's parent is the program's WPAbstract (one WPObject in the process)",
           cls != NULL && _somDescendedFrom( cls, _WPAbstract ) && _somIsA( memo, _WPObject ) );
    check( "Memo's wpSetup override ran (made from the queued setup)",
           memo != NULL && strcmp( _wpQueryTitle( memo ), "Memo: buy milk" ) == 0 && _wpQueryHandle( memo ) == h );
    if( memo ) _wpUnlockObject( memo );
    check( "WinSetObjectData reaches the DLL's override",
           WinSetObjectData( h, "TEXT=eggs" ) && _wpclsQueryObject( _WPObject, h ) == memo
           && strcmp( _wpQueryTitle( memo ), "Memo: eggs" ) == 0 );
    if( memo ) _wpUnlockObject( memo );
    check( "WinDestroyObject and WinDeregisterObjectClass",
           WinDestroyObject( h ) && WinDeregisterObjectClass( "Memo" ) );
    printf( "wps_dll_test: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
