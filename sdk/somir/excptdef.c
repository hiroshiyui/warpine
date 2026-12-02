/* SPDX-License-Identifier: GPL-3.0-or-later */
/* excptdef.c - ExceptionDef (ADR-0145): an exception: a struct of its members. Its TypeCode is its own copy,
 * freed with it. The code is Warpine's own. */
#include "excptdef.ih"
#include "irint.h"
#undef _type

SOM_Scope void SOMLINK excdf__set_type( ExceptionDef *somSelf, Environment *ev, TypeCode type )
{
    ExceptionDefData *somThis = ExceptionDefGetData( somSelf );
    (void)ev;
    wrp_ir_tc_free( somThis->type );
    somThis->type = wrp_ir_tc_dup( type );
}

SOM_Scope Description SOMLINK excdf_describe( ExceptionDef *somSelf, Environment *ev )
{
    ExceptionDefData *somThis = ExceptionDefGetData( somSelf );
    Description d = wrp_ir_description( "ExceptionDescription", sizeof( ExceptionDescription ) );
    ExceptionDescription *x = (ExceptionDescription *)d.value._value;
    if( x ) {
        x->name = Contained__get_name( somSelf, ev );
        x->id = Contained__get_id( somSelf, ev );
        x->defined_in = Contained__get_defined_in( somSelf, ev );
        x->type = somThis->type;
    }
    return( d );
}

SOM_Scope void SOMLINK excdf_somDestruct( ExceptionDef *somSelf, octet doFree, somDestructCtrl *ctrl )
{
    ExceptionDefData *somThis = ExceptionDefGetData( somSelf );
    SOM_DestructBegin( ctrl, doFree, _ExceptionDef );
    wrp_ir_tc_free( somThis->type );
    SOM_DestructEnd( ctrl, doFree );
}
