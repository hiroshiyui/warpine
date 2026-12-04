/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * plain.c - class Plain in WPSPLAIN.DLL (plain.idl). The DLL exports
 * SOMInitModule, which somFindClsInFile asks SOMLoadModule to call; the
 * program never imports it.
 */
#include "plain.ih"

SOM_Scope long SOMLINK plain_seven( Plain *somSelf, Environment *ev )
{
    (void)somSelf;
    (void)ev;
    return( 7 );
}

/* The module's initialization function: its class. */
void SOMLINK SOMInitModule( long major, long minor, char *className )
{
    (void)className;
    PlainNewClass( major, minor );
}
