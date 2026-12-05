/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * wapgreet.c - WAPGREET.DLL, the DLL wap_hello's package carries in LIB/
 * (ADR-0165: a package's DLLs come with it, no LIBPATH edited).
 */
#include <os2.h>

const char *WapGreet( void )
{
    return( "Hello from WAPGREET.DLL" );
}

ULONG WapAdd( ULONG a, ULONG b )
{
    return( a + b );
}
