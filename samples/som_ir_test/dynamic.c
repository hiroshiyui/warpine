/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * som_ir_dyn - the SOM Interface Repository without libsomir (ADR-0145
 * addendum): the program links only the SOM kernel's bindings, so
 * somInterfaceRepository loads the Repository class from SOMIR.DLL (on
 * the LIBPATH), and somFindClass loads another class of it through its
 * dllname modifier in som.ir. Methods are called by name. Prints ok /
 * FAIL lines.
 */
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include <som.h>

typedef SOMObject *SOMLINK lookup_id_t( SOMObject *, Environment *, char * );

static int passed, total;

static void check( int ok, const char *what )
{
    total++;
    if( ok ) passed++;
    printf( "%s %s\n", ok ? "ok" : "FAIL", what );
}

int main( void )
{
    Environment *ev = somGetGlobalEnvironment();
    SOMClassMgr *mgr = somEnvironmentNew();
    SOMObject *repo, *o;
    SOMClass *cls;
    lookup_id_t *lookup_id;
    char *file;

    repo = (SOMObject *)__get_somInterfaceRepository( mgr );
    check( repo != NULL && strcmp( _somGetClassName( repo ), "Repository" ) == 0,
           "somInterfaceRepository: a Repository from SOMIR.DLL" );
    if( repo == NULL ) goto done;
    lookup_id = (lookup_id_t *)somResolveByName( repo, "lookup_id" );
    check( lookup_id != NULL, "lookup_id, by name" );
    o = lookup_id ? lookup_id( repo, ev, "::Zoo::Animal" ) : NULL;
    check( o != NULL && strcmp( _somGetClassName( o ), "InterfaceDef" ) == 0, "::Zoo::Animal is an InterfaceDef" );
    if( o ) _somFree( o );
    file = _somLocateClassFile( mgr, somIdFromString( "AttributeDef" ), 0, 0 );
    check( file != NULL && strcmp( file, "somir.dll" ) == 0, "AttributeDef's dllname: somir.dll" );
    cls = _somFindClass( mgr, somIdFromString( "AttributeDef" ), 0, 0 );
    check( cls != NULL && strcmp( _somGetName( cls ), "AttributeDef" ) == 0, "somFindClass loads AttributeDef from it" );
    _somFree( repo );
done:
    printf( "som_ir_dyn: done %d/%d\n", passed, total );
    return( passed == total ? 0 : 1 );
}
