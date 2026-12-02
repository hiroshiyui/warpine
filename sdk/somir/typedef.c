/* SPDX-License-Identifier: GPL-3.0-or-later */
/* typedef.c - TypeDef (ADR-0145): a typedef, struct, union or enum: its type. Its TypeCode is its own copy,
 * freed with it. The code is Warpine's own. */
#include "typedef.ih"
#include "irint.h"
#undef _type

SOM_Scope void SOMLINK typdf__set_type( TypeDef *somSelf, Environment *ev, TypeCode type )
{
    TypeDefData *somThis = TypeDefGetData( somSelf );
    (void)ev;
    wrp_ir_tc_free( somThis->type );
    somThis->type = wrp_ir_tc_dup( type );
}

SOM_Scope Description SOMLINK typdf_describe( TypeDef *somSelf, Environment *ev )
{
    TypeDefData *somThis = TypeDefGetData( somSelf );
    Description d = wrp_ir_description( "TypeDescription", sizeof( TypeDescription ) );
    TypeDescription *x = (TypeDescription *)d.value._value;
    if( x ) {
        x->name = Contained__get_name( somSelf, ev );
        x->id = Contained__get_id( somSelf, ev );
        x->defined_in = Contained__get_defined_in( somSelf, ev );
        x->type = somThis->type;
    }
    return( d );
}

SOM_Scope void SOMLINK typdf_somDestruct( TypeDef *somSelf, octet doFree, somDestructCtrl *ctrl )
{
    TypeDefData *somThis = TypeDefGetData( somSelf );
    SOM_DestructBegin( ctrl, doFree, _TypeDef );
    wrp_ir_tc_free( somThis->type );
    SOM_DestructEnd( ctrl, doFree );
}
