/* SPDX-License-Identifier: GPL-3.0-or-later */
/* constdef.c - ConstantDef (ADR-0145): a constant's type and value. The
 * value is the object's own copy (a string's text too), freed with it.
 * The code is Warpine's own. */
#include <string.h>
#include "constdef.ih"
#include "irint.h"
#undef _type
#undef _value

static void free_value( any *v )
{
    Environment *ev = somGetGlobalEnvironment();
    if( v->_value && v->_type && TypeCode_kind( v->_type, ev ) == tk_string ) SOMFree( *(string *)v->_value );
    SOMFree( v->_value );
    wrp_ir_tc_free( v->_type );
    memset( v, 0, sizeof( *v ) );
}

SOM_Scope void SOMLINK cnstdf__set_type( ConstantDef *somSelf, Environment *ev, TypeCode type )
{
    ConstantDefData *somThis = ConstantDefGetData( somSelf );
    (void)ev;
    wrp_ir_tc_free( somThis->type );
    somThis->type = wrp_ir_tc_dup( type );
}

SOM_Scope void SOMLINK cnstdf__set_value( ConstantDef *somSelf, Environment *ev, any value )
{
    ConstantDefData *somThis = ConstantDefGetData( somSelf );
    long size;
    free_value( &somThis->value );
    if( value._type == NULL || value._value == NULL ) return;
    somThis->value._type = wrp_ir_tc_dup( value._type );
    if( TypeCode_kind( value._type, ev ) == tk_string ) {
        string *s = (string *)SOMMalloc( sizeof( string ) );
        if( s ) *s = wrp_ir_strdup( *(string *)value._value );
        somThis->value._value = s;
        return;
    }
    size = TypeCode_size( value._type, ev );
    if( size <= 0 ) return;
    somThis->value._value = SOMMalloc( (size_t)size );
    if( somThis->value._value ) memcpy( somThis->value._value, value._value, (size_t)size );
}

SOM_Scope Description SOMLINK cnstdf_describe( ConstantDef *somSelf, Environment *ev )
{
    ConstantDefData *somThis = ConstantDefGetData( somSelf );
    Description d = wrp_ir_description( "ConstantDescription", sizeof( ConstantDescription ) );
    ConstantDescription *x = (ConstantDescription *)d.value._value;
    if( x ) {
        x->name = Contained__get_name( somSelf, ev );
        x->id = Contained__get_id( somSelf, ev );
        x->defined_in = Contained__get_defined_in( somSelf, ev );
        x->type = somThis->type;
        x->value = somThis->value;
    }
    return( d );
}

SOM_Scope void SOMLINK cnstdf_somDestruct( ConstantDef *somSelf, octet doFree, somDestructCtrl *ctrl )
{
    ConstantDefData *somThis = ConstantDefGetData( somSelf );
    SOM_DestructBegin( ctrl, doFree, _ConstantDef );
    wrp_ir_tc_free( somThis->type );
    free_value( &somThis->value );
    SOM_DestructEnd( ctrl, doFree );
}
