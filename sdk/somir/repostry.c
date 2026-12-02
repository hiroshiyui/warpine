/* SPDX-License-Identifier: GPL-3.0-or-later */
/* repostry.c - Repository (ADR-0145): objects by RepositoryId, SOM
 * modifiers by id and name, and the cache of objects made for
 * descriptions. As a Container it holds the global objects. The code is
 * Warpine's own. */
#include <string.h>
#include "repostry.ih"
#include "irint.h"

SOM_Scope Contained *SOMLINK repo_lookup_id( Repository *somSelf, Environment *ev, RepositoryId search_id )
{
    const IrRec *r = wrp_ir_find( search_id );
    (void)somSelf; (void)ev;
    return( r ? (Contained *)wrp_ir_object( r ) : NULL );
}

SOM_Scope string SOMLINK repo_lookup_modifier( Repository *somSelf, Environment *ev, RepositoryId id, string modifier )
{
    const IrRec *r = wrp_ir_find( id );
    unsigned long i;
    (void)somSelf; (void)ev;
    if( r == NULL || modifier == NULL ) return( NULL );
    for( i = 0; i < r->nmods; i++ ) {
        if( strcmp( r->strings + r->mods[2 * i], modifier ) == 0 ) return( wrp_ir_strdup( r->strings + r->mods[2 * i + 1] ) );
    }
    return( NULL );
}

SOM_Scope void SOMLINK repo_release_cache( Repository *somSelf, Environment *ev )
{
    (void)somSelf; (void)ev;
    wrp_ir_release_cache();
}
