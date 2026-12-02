/* SPDX-License-Identifier: GPL-3.0-or-later */
/* moduledf.c - ModuleDef (ADR-0145): a module, described by its name, id
 * and container. The code is Warpine's own. */
#include "moduledf.ih"
#include "irint.h"

SOM_Scope Description SOMLINK moddf_describe( ModuleDef *somSelf, Environment *ev )
{
    Description d = wrp_ir_description( "ModuleDescription", sizeof( ModuleDescription ) );
    ModuleDescription *m = (ModuleDescription *)d.value._value;
    if( m ) {
        m->name = Contained__get_name( somSelf, ev );
        m->id = Contained__get_id( somSelf, ev );
        m->defined_in = Contained__get_defined_in( somSelf, ev );
    }
    return( d );
}
