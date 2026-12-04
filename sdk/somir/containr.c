/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * containr.c - Container (ADR-0145): the objects a module, an interface,
 * an operation or the Repository holds, found by kind and by name, with
 * their descriptions. An interface's inherited objects are its base
 * interfaces' (and theirs), unless excluded. The code is Warpine's own.
 */
#include <string.h>
#include "containr.ih"
#include "irint.h"

#define MAX_BASES 64    /* interfaces visited for inherited objects */
/* How deep lookup_name searches nested containers at most: a well-formed
 * repository nests far less, and a file whose records contain each other
 * (A in B, B in A) would otherwise recurse without end. */
#define MAX_NESTING 32

/* A container searched, with the levels left below it then. */
typedef struct Visit {
    const char *id;
    long levels;
} Visit;

/* A growing list of records, and the containers searched for them. */
typedef struct Found {
    const IrRec **r;
    unsigned long n, max;
    Visit *v;
    unsigned long nv, maxv;
} Found;

/* Whether container `id` needs searching `levels` deep (-1: all): not when
 * this lookup searched it as deep already, which a cycle of containers or
 * a base interface reached twice would repeat. Remembered if so. */
static int first_visit( Found *f, const char *id, long levels )
{
    unsigned long i;
    for( i = 0; i < f->nv; i++ ) {
        if( strcmp( f->v[i].id, id ) == 0 ) {
            if( f->v[i].levels < 0 || ( levels >= 0 && f->v[i].levels >= levels ) ) return( 0 );
            f->v[i].levels = levels;
            return( 1 );
        }
    }
    if( f->nv == f->maxv ) {
        unsigned long max = f->maxv ? 2 * f->maxv : 16;
        Visit *grown = (Visit *)SOMRealloc( (void *)f->v, max * sizeof( *grown ) );
        if( grown == NULL ) return( 0 );
        f->v = grown;
        f->maxv = max;
    }
    f->v[f->nv].id = id;
    f->v[f->nv].levels = levels;
    f->nv++;
    return( 1 );
}

static void found_add( Found *f, const IrRec *r )
{
    unsigned long i;
    for( i = 0; i < f->n; i++ ) if( f->r[i] == r ) return;
    if( f->n == f->max ) {
        unsigned long max = f->max ? 2 * f->max : 16;
        const IrRec **grown = (const IrRec **)SOMRealloc( (void *)f->r, max * sizeof( *grown ) );
        if( grown == NULL ) return;
        f->r = grown;
        f->max = max;
    }
    f->r[f->n++] = r;
}

static int kind_matches( const IrRec *r, const char *limit )
{
    return( limit == NULL || *limit == '\0' || strcmp( limit, "all" ) == 0
            || strcmp( limit, wrp_ir_kind_name( r->kind ) ) == 0 );
}

static int is_container( const IrRec *r )
{
    return( r->kind == IR_MODULE || r->kind == IR_INTERFACE || r->kind == IR_OPERATION );
}

/* The ids whose objects `id` holds: itself, and for an interface with
 * inherited objects its base interfaces, transitively. */
static unsigned long scopes( const char *id, boolean exclude_inherited, const char **out )
{
    unsigned long n = 1, at;
    out[0] = id;
    if( exclude_inherited ) return( n );
    for( at = 0; at < n; at++ ) {
        const IrRec *r = wrp_ir_find( out[at] );
        IrCur c = { r, 0, 0 };
        unsigned long k, i, j;
        if( r == NULL || r->kind != IR_INTERFACE ) continue;
        k = wrp_ir_word( &c );
        for( i = 0; i < k && !c.bad && n < MAX_BASES; i++ ) {
            const char *base = wrp_ir_string( &c );
            for( j = 0; j < n && strcmp( out[j], base ) != 0; j++ ) {}
            if( j == n ) out[n++] = base;
        }
    }
    return( n );
}

/* The records held by `id` (inherited ones too unless excluded) whose kind
 * and name match, searched `levels` deep (-1: all levels), `depth` the
 * nesting reached. */
static void collect( Found *f, const char *id, const char *name, long levels, const char *limit,
                     boolean exclude_inherited, int depth )
{
    const char *ids[MAX_BASES];
    unsigned long n, s, i, k;
    if( depth > MAX_NESTING || !first_visit( f, id, levels ) ) return;
    n = scopes( id, exclude_inherited, ids );
    for( s = 0; s < n; s++ ) {
        const IrRec **kids;
        k = wrp_ir_children( ids[s], &kids );
        for( i = 0; i < k; i++ ) {
            const IrRec *r = kids[i];
            if( kind_matches( r, limit ) && ( name == NULL || strcmp( r->name, name ) == 0 ) ) found_add( f, r );
            if( name != NULL && levels != 1 && is_container( r ) ) {
                collect( f, r->id, name, levels < 0 ? -1 : levels - 1, limit, exclude_inherited, depth + 1 );
            }
        }
        SOMFree( (void *)kids );
    }
}

static _IDL_SEQUENCE_Contained objects( Found *f )
{
    _IDL_SEQUENCE_Contained seq = { 0, 0, NULL };
    unsigned long i;
    seq._buffer = (Contained **)SOMMalloc( ( f->n + 1 ) * sizeof( Contained * ) );
    if( seq._buffer != NULL ) {
        for( i = 0; i < f->n; i++ ) {
            SOMObject *o = wrp_ir_object( f->r[i] );
            if( o ) seq._buffer[seq._length++] = (Contained *)o;
        }
        seq._maximum = seq._length;
    }
    SOMFree( (void *)f->r );
    SOMFree( (void *)f->v );
    return( seq );
}

SOM_Scope _IDL_SEQUENCE_Contained SOMLINK contr_contents( Container *somSelf, Environment *ev,
                                                          InterfaceName limit_type, boolean exclude_inherited )
{
    Found f = { NULL, 0, 0, NULL, 0, 0 };
    collect( &f, wrp_ir_container_id( somSelf, ev ), NULL, 1, limit_type, exclude_inherited, 0 );
    return( objects( &f ) );
}

SOM_Scope _IDL_SEQUENCE_Contained SOMLINK contr_lookup_name( Container *somSelf, Environment *ev,
                                                             Identifier search_name, long levels_to_search,
                                                             InterfaceName limit_type, boolean exclude_inherited )
{
    Found f = { NULL, 0, 0, NULL, 0, 0 };
    if( search_name != NULL && levels_to_search != 0 ) {
        collect( &f, wrp_ir_container_id( somSelf, ev ), search_name, levels_to_search, limit_type, exclude_inherited,
                 0 );
    }
    return( objects( &f ) );
}

SOM_Scope _IDL_SEQUENCE_ContainerDescription SOMLINK contr_describe_contents( Container *somSelf, Environment *ev,
                                                                              InterfaceName limit_type,
                                                                              boolean exclude_inherited,
                                                                              long max_returned_objs )
{
    _IDL_SEQUENCE_ContainerDescription seq = { 0, 0, NULL };
    _IDL_SEQUENCE_Contained all = Container_contents( somSelf, ev, limit_type, exclude_inherited );
    unsigned long i, n = all._length;
    if( max_returned_objs >= 0 && (unsigned long)max_returned_objs < n ) n = (unsigned long)max_returned_objs;
    seq._buffer = (ContainerDescription *)SOMMalloc( ( n + 1 ) * sizeof( ContainerDescription ) );
    for( i = 0; i < all._length; i++ ) {
        if( i < n && seq._buffer != NULL ) {
            Description d = Contained_describe( all._buffer[i], ev );
            seq._buffer[i].contained_object = all._buffer[i];
            seq._buffer[i].name = d.name;
            seq._buffer[i].value = d.value;
            seq._length++;
        } else {
            SOMObject_somFree( all._buffer[i] );
        }
    }
    seq._maximum = seq._length;
    SOMFree( all._buffer );
    return( seq );
}
