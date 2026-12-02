/* SPDX-License-Identifier: GPL-3.0-or-later */
/* paramdef.c - ParameterDef (ADR-0145): a parameter: its type and mode. Its TypeCode is its own copy,
 * freed with it. The code is Warpine's own. */
#include "paramdef.ih"
#include "irint.h"
#undef _type

SOM_Scope void SOMLINK parmdf__set_type( ParameterDef *somSelf, Environment *ev, TypeCode type )
{
    ParameterDefData *somThis = ParameterDefGetData( somSelf );
    (void)ev;
    wrp_ir_tc_free( somThis->type );
    somThis->type = wrp_ir_tc_dup( type );
}

SOM_Scope Description SOMLINK parmdf_describe( ParameterDef *somSelf, Environment *ev )
{
    ParameterDefData *somThis = ParameterDefGetData( somSelf );
    Description d = wrp_ir_description( "ParameterDescription", sizeof( ParameterDescription ) );
    ParameterDescription *x = (ParameterDescription *)d.value._value;
    if( x ) {
        x->name = Contained__get_name( somSelf, ev );
        x->id = Contained__get_id( somSelf, ev );
        x->defined_in = Contained__get_defined_in( somSelf, ev );
        x->type = somThis->type;
        x->mode = somThis->mode;
    }
    return( d );
}

SOM_Scope void SOMLINK parmdf_somDestruct( ParameterDef *somSelf, octet doFree, somDestructCtrl *ctrl )
{
    ParameterDefData *somThis = ParameterDefGetData( somSelf );
    SOM_DestructBegin( ctrl, doFree, _ParameterDef );
    wrp_ir_tc_free( somThis->type );
    SOM_DestructEnd( ctrl, doFree );
}
