/* SPDX-License-Identifier: GPL-3.0-or-later */
/* attribdf.c - AttributeDef (ADR-0145): an attribute: its type and mode. Its TypeCode is its own copy,
 * freed with it. The code is Warpine's own. */
#include "attribdf.ih"
#include "irint.h"
#undef _type

SOM_Scope void SOMLINK attdf__set_type( AttributeDef *somSelf, Environment *ev, TypeCode type )
{
    AttributeDefData *somThis = AttributeDefGetData( somSelf );
    (void)ev;
    wrp_ir_tc_free( somThis->type );
    somThis->type = wrp_ir_tc_dup( type );
}

SOM_Scope Description SOMLINK attdf_describe( AttributeDef *somSelf, Environment *ev )
{
    AttributeDefData *somThis = AttributeDefGetData( somSelf );
    Description d = wrp_ir_description( "AttributeDescription", sizeof( AttributeDescription ) );
    AttributeDescription *x = (AttributeDescription *)d.value._value;
    if( x ) {
        x->name = Contained__get_name( somSelf, ev );
        x->id = Contained__get_id( somSelf, ev );
        x->defined_in = Contained__get_defined_in( somSelf, ev );
        x->type = somThis->type;
        x->mode = somThis->mode;
    }
    return( d );
}

SOM_Scope void SOMLINK attdf_somDestruct( AttributeDef *somSelf, octet doFree, somDestructCtrl *ctrl )
{
    AttributeDefData *somThis = AttributeDefGetData( somSelf );
    SOM_DestructBegin( ctrl, doFree, _AttributeDef );
    wrp_ir_tc_free( somThis->type );
    SOM_DestructEnd( ctrl, doFree );
}
