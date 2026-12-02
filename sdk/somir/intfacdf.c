/* SPDX-License-Identifier: GPL-3.0-or-later */
/* intfacdf.c - InterfaceDef (ADR-0145): a class's base interfaces and
 * instance data, and the description of all its operations and
 * attributes (inherited ones too), from objects kept until Repository's
 * release_cache. The code is Warpine's own. */
#include <string.h>
#include "intfacdf.ih"
#include "irint.h"

static void free_bases( _IDL_SEQUENCE_RepositoryId *b )
{
    unsigned long i;
    for( i = 0; i < b->_length; i++ ) SOMFree( b->_buffer[i] );
    SOMFree( b->_buffer );
    memset( b, 0, sizeof( *b ) );
}

SOM_Scope void SOMLINK intdf__set_base_interfaces( InterfaceDef *somSelf, Environment *ev, _IDL_SEQUENCE_RepositoryId b )
{
    InterfaceDefData *somThis = InterfaceDefGetData( somSelf );
    unsigned long i;
    (void)ev;
    free_bases( &somThis->base_interfaces );
    somThis->base_interfaces._buffer = (RepositoryId *)SOMMalloc( ( b._length + 1 ) * sizeof( RepositoryId ) );
    if( somThis->base_interfaces._buffer == NULL ) return;
    for( i = 0; i < b._length; i++ ) somThis->base_interfaces._buffer[i] = wrp_ir_strdup( b._buffer[i] );
    somThis->base_interfaces._maximum = somThis->base_interfaces._length = b._length;
}

SOM_Scope void SOMLINK intdf__set_instanceData( InterfaceDef *somSelf, Environment *ev, TypeCode tc )
{
    InterfaceDefData *somThis = InterfaceDefGetData( somSelf );
    (void)ev;
    wrp_ir_tc_free( somThis->instanceData );
    somThis->instanceData = wrp_ir_tc_dup( tc );
}

SOM_Scope Description SOMLINK intdf_describe( InterfaceDef *somSelf, Environment *ev )
{
    Description d = wrp_ir_description( "InterfaceDescription", sizeof( InterfaceDescription ) );
    InterfaceDescription *x = (InterfaceDescription *)d.value._value;
    if( x ) {
        x->name = Contained__get_name( somSelf, ev );
        x->id = Contained__get_id( somSelf, ev );
        x->defined_in = Contained__get_defined_in( somSelf, ev );
    }
    return( d );
}

/* The descriptions of the objects of one kind it holds, inherited ones
 * too: an array of `size`-byte structs from SOMMalloc and their count. */
static void *descriptions( InterfaceDef *somSelf, Environment *ev, const char *kind, size_t size, unsigned long *count )
{
    _IDL_SEQUENCE_Contained all = Container_contents( somSelf, ev, (InterfaceName)kind, 0 );
    char *out = (char *)SOMMalloc( ( all._length + 1 ) * size );
    unsigned long i;
    *count = 0;
    for( i = 0; i < all._length; i++ ) {
        Description d = Contained_describe( all._buffer[i], ev );
        wrp_ir_cache( (SOMObject *)all._buffer[i] );
        if( out && d.value._value ) memcpy( out + ( *count )++ * size, d.value._value, size );
        SOMFree( d.value._value );
    }
    SOMFree( all._buffer );
    return( out );
}

SOM_Scope FullInterfaceDescription SOMLINK intdf_describe_interface( InterfaceDef *somSelf, Environment *ev )
{
    FullInterfaceDescription f;
    unsigned long n;
    memset( &f, 0, sizeof( f ) );
    f.name = Contained__get_name( somSelf, ev );
    f.id = Contained__get_id( somSelf, ev );
    f.defined_in = Contained__get_defined_in( somSelf, ev );
    f.operation._buffer = (OperationDescription *)descriptions( somSelf, ev, "OperationDef", sizeof( OperationDescription ), &n );
    f.operation._maximum = f.operation._length = n;
    f.attributes._buffer = (AttributeDescription *)descriptions( somSelf, ev, "AttributeDef", sizeof( AttributeDescription ), &n );
    f.attributes._maximum = f.attributes._length = n;
    return( f );
}

SOM_Scope void SOMLINK intdf_somDestruct( InterfaceDef *somSelf, octet doFree, somDestructCtrl *ctrl )
{
    InterfaceDefData *somThis = InterfaceDefGetData( somSelf );
    SOM_DestructBegin( ctrl, doFree, _InterfaceDef );
    free_bases( &somThis->base_interfaces );
    wrp_ir_tc_free( somThis->instanceData );
    SOM_DestructEnd( ctrl, doFree );
}
