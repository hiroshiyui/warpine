/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * containd.c - Contained (ADR-0145): every Interface Repository object's
 * name, id, defining container and SOM modifiers. The _set_ methods copy
 * what they are given, as the Reference says; the object frees its copies.
 * The code is Warpine's own.
 */
#include <string.h>
#include "containd.ih"
#include "irint.h"

static void free_mods( _IDL_SEQUENCE_somModifier *m )
{
    unsigned long i;
    for( i = 0; i < m->_length; i++ ) { SOMFree( m->_buffer[i].name ); SOMFree( m->_buffer[i].value ); }
    SOMFree( m->_buffer );
    memset( m, 0, sizeof( *m ) );
}

SOM_Scope void SOMLINK contd__set_name( Contained *somSelf, Environment *ev, Identifier name )
{
    ContainedData *somThis = ContainedGetData( somSelf );
    (void)ev;
    SOMFree( somThis->name );
    somThis->name = wrp_ir_strdup( name );
}

SOM_Scope void SOMLINK contd__set_id( Contained *somSelf, Environment *ev, RepositoryId id )
{
    ContainedData *somThis = ContainedGetData( somSelf );
    (void)ev;
    SOMFree( somThis->id );
    somThis->id = wrp_ir_strdup( id );
}

SOM_Scope void SOMLINK contd__set_defined_in( Contained *somSelf, Environment *ev, RepositoryId defined_in )
{
    ContainedData *somThis = ContainedGetData( somSelf );
    (void)ev;
    SOMFree( somThis->defined_in );
    somThis->defined_in = wrp_ir_strdup( defined_in );
}

SOM_Scope void SOMLINK contd__set_somModifiers( Contained *somSelf, Environment *ev, _IDL_SEQUENCE_somModifier m )
{
    ContainedData *somThis = ContainedGetData( somSelf );
    unsigned long i;
    (void)ev;
    free_mods( &somThis->somModifiers );
    somThis->somModifiers._buffer = (somModifier *)SOMMalloc( ( m._length + 1 ) * sizeof( somModifier ) );
    if( somThis->somModifiers._buffer == NULL ) return;
    for( i = 0; i < m._length; i++ ) {
        somThis->somModifiers._buffer[i].name = wrp_ir_strdup( m._buffer[i].name );
        somThis->somModifiers._buffer[i].value = wrp_ir_strdup( m._buffer[i].value );
    }
    somThis->somModifiers._maximum = somThis->somModifiers._length = m._length;
}

/* The object that defines this one, or none for a global one. */
SOM_Scope _IDL_SEQUENCE_Container SOMLINK contd_within( Contained *somSelf, Environment *ev )
{
    ContainedData *somThis = ContainedGetData( somSelf );
    _IDL_SEQUENCE_Container seq = { 0, 0, NULL };
    const IrRec *r = wrp_ir_find( somThis->defined_in );
    SOMObject *o;
    (void)ev;
    if( r == NULL || ( o = wrp_ir_object( r ) ) == NULL ) return( seq );
    seq._buffer = (Container **)SOMMalloc( sizeof( Container * ) );
    if( seq._buffer == NULL ) { SOMObject_somFree( o ); return( seq ); }
    seq._buffer[0] = (Container *)o;
    seq._maximum = seq._length = 1;
    return( seq );
}

/* Overridden by each kind; a Contained of no kind describes nothing. */
SOM_Scope Description SOMLINK contd_describe( Contained *somSelf, Environment *ev )
{
    Description d;
    (void)somSelf; (void)ev;
    memset( &d, 0, sizeof( d ) );
    d.name = (Identifier)"";
    return( d );
}

SOM_Scope void SOMLINK contd_somDestruct( Contained *somSelf, octet doFree, somDestructCtrl *ctrl )
{
    ContainedData *somThis = ContainedGetData( somSelf );
    SOM_DestructBegin( ctrl, doFree, _Contained );
    SOMFree( somThis->name );
    SOMFree( somThis->id );
    SOMFree( somThis->defined_in );
    free_mods( &somThis->somModifiers );
    SOM_DestructEnd( ctrl, doFree );
}
