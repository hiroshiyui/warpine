/* SPDX-License-Identifier: GPL-3.0-or-later */
/*
 * irstore.c - the Interface Repository's store (ADR-0145): the files of
 * SOMIR read once per process, left to right, as one repository in which
 * the right-most definition of an id wins; the records' TypeCodes built
 * through WrpTypeCodeNewV; objects made for records; and the cache of
 * objects made for descriptions. A file that is not well formed is left
 * out as a whole. The code and the file format are Warpine's own.
 */
#define INCL_DOSMISC
#include <os2.h>
#include <stdio.h>
#include <string.h>
#include "irint.h"
#include "moduledf.h"
#include "intfacdf.h"
#include "attribdf.h"
#include "operatdf.h"
#include "paramdef.h"
#include "typedef.h"
#include "constdef.h"
#include "excptdef.h"

#define IR_MAGIC        "WRPIR\x1a\0\0"
#define IR_MAGIC_LEN    8
#define IR_VERSION      1
#define IR_HEADER_WORDS 6
#define IR_MAX_FILE     ( 16L << 20 )
#define IR_MAX_DEPTH    32
#define IR_MAX_FILES    16
#define IR_PATH_MAX     260
#define IR_DEFAULT_FILE "som.ir"
#define TC_REGULAR_CASE 1
#define TC_DEFAULT_CASE 2

static int loaded;
static IrRec *recs;
static unsigned char *live;
static unsigned long nrecs;
static SOMObject **cache;
static unsigned long ncache, cache_max;

/* ---- Reading a record's words ---- */

unsigned long wrp_ir_word( IrCur *c )
{
    if( c->bad || c->at >= c->rec->ndata ) { c->bad = 1; return( 0 ); }
    return( c->rec->data[c->at++] );
}

static const char *string_at( const IrRec *r, unsigned long o )
{
    return( o < r->strings_len ? r->strings + o : NULL );
}

const char *wrp_ir_string( IrCur *c )
{
    const char *s = string_at( c->rec, wrp_ir_word( c ) );
    if( s == NULL ) { c->bad = 1; return( "" ); }
    return( s );
}

static void skip_tc_at( IrCur *c, int depth )
{
    unsigned long kind, n, i;
    if( depth > IR_MAX_DEPTH ) { c->bad = 1; return; }
    kind = wrp_ir_word( c );
    switch( kind ) {
    case tk_objref: case tk_self: wrp_ir_string( c ); break;
    case tk_string: wrp_ir_word( c ); break;
    case tk_sequence: case tk_array: skip_tc_at( c, depth + 1 ); wrp_ir_word( c ); break;
    case tk_pointer: skip_tc_at( c, depth + 1 ); break;
    case tk_foreign: wrp_ir_string( c ); wrp_ir_string( c ); wrp_ir_word( c ); break;
    case tk_struct:
        wrp_ir_string( c );
        n = wrp_ir_word( c );
        for( i = 0; i < n && !c->bad; i++ ) { wrp_ir_string( c ); skip_tc_at( c, depth + 1 ); }
        break;
    case tk_union:
        wrp_ir_string( c );
        skip_tc_at( c, depth + 1 );
        n = wrp_ir_word( c );
        for( i = 0; i < n && !c->bad; i++ ) {
            unsigned long flag = wrp_ir_word( c );
            if( flag != TC_REGULAR_CASE && flag != TC_DEFAULT_CASE ) c->bad = 1;
            wrp_ir_word( c ); wrp_ir_string( c ); skip_tc_at( c, depth + 1 );
        }
        break;
    case tk_enum:
        wrp_ir_string( c );
        n = wrp_ir_word( c );
        for( i = 0; i < n && !c->bad; i++ ) wrp_ir_string( c );
        break;
    default:
        if( kind > tk_Principal ) c->bad = 1;
        break;
    }
}

void wrp_ir_skip_tc( IrCur *c )
{
    skip_tc_at( c, 0 );
}

/* `words` (n of them, from SOMMalloc) made into a TypeCode; the members'
 * TypeCodes in it are taken, or freed when it cannot be made. */
static TypeCode tc_from( unsigned long *words, unsigned long n, const unsigned char *is_tc )
{
    TypeCode tc = WrpTypeCodeNewV( words );
    unsigned long i;
    if( tc == NULL ) {
        for( i = 0; i < n; i++ ) if( is_tc[i] && words[i] ) wrp_ir_tc_free( (TypeCode)words[i] );
    }
    SOMFree( words );
    SOMFree( (void *)is_tc );
    return( tc );
}

static TypeCode build_tc( IrCur *c, int depth )
{
    unsigned long kind, n, i, k, max;
    unsigned long *w;
    unsigned char *is_tc;
    TypeCode inner;
    if( depth > IR_MAX_DEPTH ) { c->bad = 1; return( NULL ); }
    kind = wrp_ir_word( c );
    if( c->bad ) return( NULL );
    switch( kind ) {
    case tk_objref: return( TypeCodeNew( tk_objref, wrp_ir_string( c ) ) );
    case tk_self: return( TypeCodeNew( tk_self, wrp_ir_string( c ) ) );
    case tk_string: return( TypeCodeNew( tk_string, (long)wrp_ir_word( c ) ) );
    case tk_sequence:
    case tk_array:
        inner = build_tc( c, depth + 1 );
        n = wrp_ir_word( c );
        if( inner == NULL || c->bad ) { wrp_ir_tc_free( inner ); return( NULL ); }
        return( TypeCodeNew( (TCKind)kind, inner, (long)n ) );
    case tk_pointer:
        inner = build_tc( c, depth + 1 );
        return( inner ? TypeCodeNew( tk_pointer, inner ) : NULL );
    case tk_foreign: {
        const char *name = wrp_ir_string( c );
        const char *ctx = wrp_ir_string( c );
        return( TypeCodeNew( tk_foreign, name, ctx, (long)wrp_ir_word( c ) ) );
    }
    case tk_struct:
    case tk_union:
    case tk_enum:
        break;
    default:
        return( kind <= tk_Principal ? TypeCodeNew( (TCKind)kind ) : NULL );
    }
    /* A struct, union or enum: its words for WrpTypeCodeNewV. */
    {
        const char *name = wrp_ir_string( c );
        TypeCode sw = NULL;
        if( kind == tk_union ) sw = build_tc( c, depth + 1 );
        n = wrp_ir_word( c );
        if( c->bad || ( kind == tk_union && sw == NULL ) || n > c->rec->ndata ) {
            wrp_ir_tc_free( sw );
            c->bad = 1;
            return( NULL );
        }
        max = 4 + 4 * n;
        w = (unsigned long *)SOMMalloc( max * sizeof( *w ) );
        is_tc = (unsigned char *)SOMMalloc( max );
        if( w == NULL || is_tc == NULL ) {
            SOMFree( w ); SOMFree( is_tc ); wrp_ir_tc_free( sw );
            return( NULL );
        }
        memset( is_tc, 0, max );
        k = 0;
        w[k++] = kind;
        w[k++] = (unsigned long)name;
        if( kind == tk_union ) { is_tc[k] = 1; w[k++] = (unsigned long)sw; }
        for( i = 0; i < n && !c->bad; i++ ) {
            if( kind == tk_enum ) { w[k++] = (unsigned long)wrp_ir_string( c ); continue; }
            if( kind == tk_union ) {
                w[k++] = wrp_ir_word( c );    /* flag */
                w[k++] = wrp_ir_word( c );    /* label */
            }
            w[k++] = (unsigned long)wrp_ir_string( c );
            is_tc[k] = 1;
            w[k] = (unsigned long)build_tc( c, depth + 1 );
            if( w[k++] == 0 ) c->bad = 1;
        }
        w[k++] = 0;
        if( c->bad ) {
            for( i = 0; i < k; i++ ) if( is_tc[i] && w[i] ) wrp_ir_tc_free( (TypeCode)w[i] );
            SOMFree( w ); SOMFree( is_tc );
            return( NULL );
        }
        return( tc_from( w, k, is_tc ) );
    }
}

TypeCode wrp_ir_tc( IrCur *c )
{
    return( build_tc( c, 0 ) );
}

/* ---- Loading ---- */

/* Whether record `r`'s own words are well formed for its kind. */
static int record_ok( const IrRec *r )
{
    IrCur c = { r, 0, 0 };
    unsigned long n, i;
    switch( r->kind ) {
    case IR_MODULE: break;
    case IR_INTERFACE:
        n = wrp_ir_word( &c );
        for( i = 0; i < n && !c.bad; i++ ) wrp_ir_string( &c );
        wrp_ir_skip_tc( &c );
        break;
    case IR_ATTRIBUTE: case IR_PARAMETER: wrp_ir_skip_tc( &c ); wrp_ir_word( &c ); break;
    case IR_OPERATION:
        wrp_ir_skip_tc( &c );
        wrp_ir_word( &c );
        for( n = wrp_ir_word( &c ), i = 0; i < n && !c.bad; i++ ) wrp_ir_string( &c );
        for( n = wrp_ir_word( &c ), i = 0; i < n && !c.bad; i++ ) wrp_ir_string( &c );
        break;
    case IR_TYPEDEF: case IR_EXCEPTION: wrp_ir_skip_tc( &c ); break;
    case IR_CONSTANT:
        wrp_ir_skip_tc( &c );
        if( wrp_ir_word( &c ) == 1 ) wrp_ir_string( &c ); else wrp_ir_word( &c );
        break;
    default: return( 0 );
    }
    return( !c.bad && c.at == r->ndata );
}

static unsigned long le32( const unsigned char *p )
{
    return( p[0] | ( (unsigned long)p[1] << 8 ) | ( (unsigned long)p[2] << 16 ) | ( (unsigned long)p[3] << 24 ) );
}

/* The records of the file's bytes added to the store; the bytes are kept
 * when the file is well formed, else freed. */
static void add_file( unsigned char *bytes, unsigned long len )
{
    unsigned long count, at_strings, nstrings, nwords, at, i;
    const unsigned long *words;
    const char *strings;
    IrRec *grown;
    if( len < IR_HEADER_WORDS * 4 || memcmp( bytes, IR_MAGIC, IR_MAGIC_LEN ) != 0
        || le32( bytes + 8 ) != IR_VERSION ) goto bad;
    count = le32( bytes + 12 );
    at_strings = le32( bytes + 16 );
    nstrings = le32( bytes + 20 );
    if( at_strings < IR_HEADER_WORDS * 4 || at_strings % 4 != 0 || at_strings > len
        || nstrings != len - at_strings || nstrings == 0 || bytes[len - 1] != 0 ) goto bad;
    words = (const unsigned long *)( bytes + IR_HEADER_WORDS * 4 );
    nwords = ( at_strings - IR_HEADER_WORDS * 4 ) / 4;
    strings = (const char *)bytes + at_strings;
    if( count > nwords ) goto bad;
    grown = (IrRec *)SOMRealloc( recs, ( nrecs + count + 1 ) * sizeof( IrRec ) );
    if( grown == NULL ) goto bad;
    recs = grown;
    for( at = 0, i = 0; i < count; i++ ) {
        IrRec *r = &recs[nrecs + i];
        unsigned long size = at < nwords ? words[at] : 0;
        if( size < 6 || size > nwords - at ) goto bad;
        r->kind = words[at + 1];
        r->strings = strings;
        r->strings_len = nstrings;
        r->name = string_at( r, words[at + 2] );
        r->id = string_at( r, words[at + 3] );
        r->defined_in = string_at( r, words[at + 4] );
        r->nmods = words[at + 5];
        if( r->name == NULL || r->id == NULL || r->defined_in == NULL || r->nmods > ( size - 6 ) / 2 ) goto bad;
        /* A record that contains itself: no well-formed file has one. */
        if( strcmp( r->id, r->defined_in ) == 0 ) goto bad;
        r->mods = words + at + 6;
        r->data = r->mods + 2 * r->nmods;
        r->ndata = size - 6 - 2 * r->nmods;
        for( unsigned long m = 0; m < 2 * r->nmods; m++ ) if( string_at( r, r->mods[m] ) == NULL ) goto bad;
        if( !record_ok( r ) ) goto bad;
        at += size;
    }
    if( at != nwords ) goto bad;
    nrecs += count;
    return;
bad:
    SOMFree( bytes );
}

static void read_file( const char *path )
{
    FILE *f = fopen( path, "rb" );
    long len;
    unsigned char *bytes;
    if( f == NULL ) return;
    if( fseek( f, 0, SEEK_END ) == 0 && ( len = ftell( f ) ) > 0 && len <= IR_MAX_FILE
        && fseek( f, 0, SEEK_SET ) == 0 && ( bytes = (unsigned char *)SOMMalloc( (size_t)len ) ) != NULL ) {
        if( fread( bytes, 1, (size_t)len, f ) == (size_t)len ) add_file( bytes, (unsigned long)len );
        else SOMFree( bytes );
    }
    fclose( f );
}

static void load( void )
{
    PSZ list = NULL;
    const char *p;
    char path[IR_PATH_MAX];
    unsigned long i, j, files = 0;
    if( loaded ) return;
    loaded = 1;
    if( DosScanEnv( (PCSZ)"SOMIR", &list ) != 0 || list == NULL ) list = (PSZ)IR_DEFAULT_FILE;
    for( p = (const char *)list; *p && files < IR_MAX_FILES; ) {
        size_t n = 0;
        while( *p == ' ' || *p == ';' ) p++;
        while( p[n] && p[n] != ';' ) n++;
        while( n > 0 && p[n - 1] == ' ' ) n--;
        if( n > 0 && n < sizeof( path ) ) {
            memcpy( path, p, n );
            path[n] = '\0';
            read_file( path );
            files++;
        }
        p += n;
        while( *p && *p != ';' ) p++;
    }
    live = (unsigned char *)SOMMalloc( nrecs + 1 );
    if( live == NULL ) { nrecs = 0; return; }
    for( i = 0; i < nrecs; i++ ) {
        live[i] = 1;
        for( j = i + 1; j < nrecs; j++ ) {
            if( strcmp( recs[i].id, recs[j].id ) == 0 ) { live[i] = 0; break; }
        }
    }
}

const IrRec *wrp_ir_find( const char *id )
{
    unsigned long i;
    load();
    if( id == NULL || *id == '\0' ) return( NULL );
    for( i = 0; i < nrecs; i++ ) if( live[i] && strcmp( recs[i].id, id ) == 0 ) return( &recs[i] );
    return( NULL );
}

unsigned long wrp_ir_children( const char *id, const IrRec ***out )
{
    unsigned long i, n = 0;
    load();
    *out = (const IrRec **)SOMMalloc( ( nrecs + 1 ) * sizeof( **out ) );
    if( *out == NULL ) return( 0 );
    for( i = 0; i < nrecs; i++ ) {
        if( live[i] && strcmp( recs[i].defined_in, id ? id : "" ) == 0 ) ( *out )[n++] = &recs[i];
    }
    return( n );
}

const char *wrp_ir_kind_name( unsigned long kind )
{
    static const char *const names[] = { "", "ModuleDef", "InterfaceDef", "AttributeDef", "OperationDef",
                                         "ParameterDef", "TypeDef", "ConstantDef", "ExceptionDef" };
    return( kind < sizeof( names ) / sizeof( names[0] ) ? names[kind] : "" );
}

/* ---- Copies ---- */

char *wrp_ir_strdup( const char *s )
{
    char *d;
    if( s == NULL ) return( NULL );
    d = (char *)SOMMalloc( strlen( s ) + 1 );
    if( d ) strcpy( d, s );
    return( d );
}

TypeCode wrp_ir_tc_dup( TypeCode tc )
{
    return( tc ? TypeCode_copy( tc, somGetGlobalEnvironment() ) : NULL );
}

void wrp_ir_tc_free( TypeCode tc )
{
    if( tc ) TypeCode_free( tc, somGetGlobalEnvironment() );
}

Description wrp_ir_description( const char *name, long size )
{
    Description d;
    d.name = (Identifier)name;
    d.value._type = wrp_ir_desc_tc( name, size );
    d.value._value = SOMMalloc( (size_t)size );
    if( d.value._value ) memset( d.value._value, 0, (size_t)size );
    return( d );
}

TypeCode wrp_ir_desc_tc( const char *name, long size )
{
    static struct { const char *name; TypeCode tc; } kinds[16];
    unsigned long i;
    for( i = 0; i < sizeof( kinds ) / sizeof( kinds[0] ); i++ ) {
        if( kinds[i].name == NULL ) {
            kinds[i].name = name;
            kinds[i].tc = TypeCodeNew( tk_foreign, name, "", size );
            return( kinds[i].tc );
        }
        if( strcmp( kinds[i].name, name ) == 0 ) return( kinds[i].tc );
    }
    return( NULL );
}

const char *wrp_ir_container_id( SOMObject *o, Environment *ev )
{
    if( ContainedClassData.classObject && SOMObject_somIsA( o, ContainedClassData.classObject ) ) {
        const char *id = Contained__get_id( (Contained *)o, ev );
        return( id ? id : "" );
    }
    return( "" );
}

/* ---- Objects ---- */

/* The record's mode word as its enum's value (the enums count from 1). */
#define MODE( w ) ( (unsigned long)( w ) + 1 )

SOMObject *wrp_ir_object( const IrRec *r )
{
    Environment *ev = somGetGlobalEnvironment();
    IrCur c = { r, 0, 0 };
    SOMObject *o;
    _IDL_SEQUENCE_somModifier mods;
    somModifier *buf;
    unsigned long i, n;
    TypeCode tc;
    switch( r->kind ) {
    case IR_MODULE: o = (SOMObject *)ModuleDefNew(); break;
    case IR_INTERFACE: o = (SOMObject *)InterfaceDefNew(); break;
    case IR_ATTRIBUTE: o = (SOMObject *)AttributeDefNew(); break;
    case IR_OPERATION: o = (SOMObject *)OperationDefNew(); break;
    case IR_PARAMETER: o = (SOMObject *)ParameterDefNew(); break;
    case IR_TYPEDEF: o = (SOMObject *)TypeDefNew(); break;
    case IR_CONSTANT: o = (SOMObject *)ConstantDefNew(); break;
    case IR_EXCEPTION: o = (SOMObject *)ExceptionDefNew(); break;
    default: return( NULL );
    }
    if( o == NULL ) return( NULL );
    Contained__set_name( (Contained *)o, ev, (Identifier)r->name );
    Contained__set_id( (Contained *)o, ev, (RepositoryId)r->id );
    Contained__set_defined_in( (Contained *)o, ev, (RepositoryId)r->defined_in );
    buf = (somModifier *)SOMMalloc( ( r->nmods + 1 ) * sizeof( *buf ) );
    if( buf ) {
        for( i = 0; i < r->nmods; i++ ) {
            buf[i].name = (string)string_at( r, r->mods[2 * i] );
            buf[i].value = (string)string_at( r, r->mods[2 * i + 1] );
        }
        mods._maximum = mods._length = r->nmods;
        mods._buffer = buf;
        Contained__set_somModifiers( (Contained *)o, ev, mods );
        SOMFree( buf );
    }
    switch( r->kind ) {
    case IR_INTERFACE: {
        _IDL_SEQUENCE_RepositoryId bases;
        n = wrp_ir_word( &c );
        bases._buffer = (RepositoryId *)SOMMalloc( ( n + 1 ) * sizeof( RepositoryId ) );
        if( bases._buffer ) {
            for( i = 0; i < n; i++ ) bases._buffer[i] = (RepositoryId)wrp_ir_string( &c );
            bases._maximum = bases._length = n;
            InterfaceDef__set_base_interfaces( (InterfaceDef *)o, ev, bases );
            SOMFree( bases._buffer );
        }
        tc = wrp_ir_tc( &c );
        InterfaceDef__set_instanceData( (InterfaceDef *)o, ev, tc );
        wrp_ir_tc_free( tc );
        break;
    }
    case IR_ATTRIBUTE:
        tc = wrp_ir_tc( &c );
        AttributeDef__set_type( (AttributeDef *)o, ev, tc );
        wrp_ir_tc_free( tc );
        AttributeDef__set_mode( (AttributeDef *)o, ev, MODE( wrp_ir_word( &c ) ) );
        break;
    case IR_OPERATION: {
        _IDL_SEQUENCE_ContextIdentifier ctx;
        tc = wrp_ir_tc( &c );
        OperationDef__set_result( (OperationDef *)o, ev, tc );
        wrp_ir_tc_free( tc );
        OperationDef__set_mode( (OperationDef *)o, ev, MODE( wrp_ir_word( &c ) ) );
        n = wrp_ir_word( &c );
        ctx._buffer = (ContextIdentifier *)SOMMalloc( ( n + 1 ) * sizeof( ContextIdentifier ) );
        if( ctx._buffer ) {
            for( i = 0; i < n; i++ ) ctx._buffer[i] = (ContextIdentifier)wrp_ir_string( &c );
            ctx._maximum = ctx._length = n;
            OperationDef__set_contexts( (OperationDef *)o, ev, ctx );
            SOMFree( ctx._buffer );
        }
        break;
    }
    case IR_PARAMETER:
        tc = wrp_ir_tc( &c );
        ParameterDef__set_type( (ParameterDef *)o, ev, tc );
        wrp_ir_tc_free( tc );
        ParameterDef__set_mode( (ParameterDef *)o, ev, MODE( wrp_ir_word( &c ) ) );
        break;
    case IR_TYPEDEF:
        tc = wrp_ir_tc( &c );
        TypeDef__set_type( (TypeDef *)o, ev, tc );
        wrp_ir_tc_free( tc );
        break;
    case IR_EXCEPTION:
        tc = wrp_ir_tc( &c );
        ExceptionDef__set_type( (ExceptionDef *)o, ev, tc );
        wrp_ir_tc_free( tc );
        break;
    case IR_CONSTANT: {
        any value;
        long number;
        string text;
        tc = wrp_ir_tc( &c );
        ConstantDef__set_type( (ConstantDef *)o, ev, tc );
        value._type = tc;
        if( wrp_ir_word( &c ) == 1 ) {
            text = (string)wrp_ir_string( &c );
            value._value = &text;
        } else {
            number = (long)wrp_ir_word( &c );
            value._value = &number;
        }
        ConstantDef__set_value( (ConstantDef *)o, ev, value );
        wrp_ir_tc_free( tc );
        break;
    }
    }
    return( o );
}

void wrp_ir_cache( SOMObject *o )
{
    if( o == NULL ) return;
    if( ncache == cache_max ) {
        unsigned long max = cache_max ? 2 * cache_max : 32;
        SOMObject **grown = (SOMObject **)SOMRealloc( cache, max * sizeof( *grown ) );
        if( grown == NULL ) return;    /* not kept: freed at exit */
        cache = grown;
        cache_max = max;
    }
    cache[ncache++] = o;
}

void wrp_ir_release_cache( void )
{
    while( ncache > 0 ) {
        SOMObject *o = cache[--ncache];
        SOMObject_somFree( o );
    }
}
